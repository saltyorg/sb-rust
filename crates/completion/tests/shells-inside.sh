#!/usr/bin/env bash
# The inside of shells.sh: runs as root in a throwaway ubuntu:<release>
# container, with the sb under test at /check/sb, installed as
# /usr/local/bin/sb, and results written to /out. $1 is the release. Its last line is
# `RESULT: <release>: passed` or the first failure.
#
# Real shells from apt (bash with bash-completion, zsh, fish) and a user,
# `sbuser`, whose login shell is each in turn, driven in tmux with real
# Tab presses. The completion files are the ones sb puts in each shell's
# loading directory (completion spec, "`sb completion`"), and the user's
# own setup is only a key that copies the edited line to ~/captured
# (sb-go's cmd/completion_shell_linux_test.go captures it the same way):
# Ctrl-X, bound in ~/.bashrc, ~/.zshrc and fish's config.fish.
set -euo pipefail
rel=$1
export DEBIAN_FRONTEND=noninteractive
fail() { echo "RESULT: $rel: FAIL: $*"; exit 1; }
note() { echo "NOTE: $*" | tee -a /out/notes.txt; }

apt-get update -qq >/dev/null
apt-get install -y -qq bash-completion zsh fish tmux sudo git make gawk ca-certificates >/out/packages.log 2>&1
install -m 0755 /check/sb /usr/local/bin/sb
{
  echo "bash $(bash -c 'echo $BASH_VERSION')"
  dpkg-query -W -f='${Package} ${Version}\n' bash-completion zsh fish tmux
} >/out/versions.txt

blesh_pid=""
cleanup_inside() {
  if [ -n "$blesh_pid" ] && kill -0 "$blesh_pid" 2>/dev/null; then
    kill "$blesh_pid" 2>/dev/null || true
    wait "$blesh_pid" 2>/dev/null || true
  fi
}
trap cleanup_inside EXIT

# Fetch and build ble.sh (pinned commit) in the background while earlier
# completion tests run, then wait for it right before the ble.sh cases.
blesh_commit=152942758f567e51fd17bdc7b3783d27b3c476aa
(
  mkdir -p /tmp/ble.sh &&
    git -C /tmp/ble.sh init -q &&
    git -C /tmp/ble.sh remote add origin https://github.com/akinomyoga/ble.sh.git &&
    git -C /tmp/ble.sh fetch -q --depth 1 origin "$blesh_commit" &&
    git -C /tmp/ble.sh checkout -q FETCH_HEAD &&
    git -C /tmp/ble.sh submodule update -q --depth 1 --init --recursive &&
    make -C /tmp/ble.sh install PREFIX=/usr/local
) >/out/blesh.log 2>&1 &
blesh_pid=$!

# The tag cache sb writes, at the default Saltbox root: Saltbox's tags and
# Sandbox's (keyed by the default appdata root's sandbox), readable by
# every user, as sb leaves it (0644).
mkdir -p /srv/git/saltbox
cat >/srv/git/saltbox/cache.json <<'EOF'
{"/srv/git/saltbox": {"commit": "a", "tags": ["plex", "radarr", "sonarr"]},
 "/opt/sandbox": {"commit": "a", "tags": ["plex"]}}
EOF
chmod 0644 /srv/git/saltbox/cache.json

useradd -m -s /bin/bash sbuser
home=$(getent passwd sbuser | cut -d: -f6)
# A file a fallback to file names would complete (`so<Tab>`), so a
# fallback shows.
touch "$home/sofile"
cat >>"$home/.bashrc" <<'EOF'
bind -x '"\C-x": printf "%s\n" "$READLINE_LINE" >>"${SB_CAPTURE:-$HOME/captured}"; READLINE_LINE=; READLINE_POINT=0'
EOF
cat >"$home/.zshrc" <<'EOF'
sb_capture() { print -r -- "$BUFFER" >>"${SB_CAPTURE:-$HOME/captured}"; BUFFER=; }
zle -N sb_capture
bindkey '^X' sb_capture
EOF
mkdir -p "$home/.config/fish"
cat >"$home/.config/fish/config.fish" <<'EOF'
function sb_capture
    set -l cap "$HOME/captured"
    if set -q SB_CAPTURE; and test -n "$SB_CAPTURE"
        set cap "$SB_CAPTURE"
    end
    commandline >>"$cap"
    commandline --replace ''
end
bind \cx sb_capture
EOF
chown -R sbuser:sbuser "$home"

# shellcheck disable=SC2016 # fish expands it
fish_dir=$(fish --no-config -c 'printf %s $__fish_sysconf_dir')/completions
bash_dir=/usr/local/share/bash-completion/completions
zsh_dir=/usr/local/share/zsh/site-functions
mkdir -p "$bash_dir"
note "fish loads from $fish_dir; zsh's clean fpath: $(zsh -d -f -c 'print -l $fpath' | tr '\n' ' ')"

# Verification item 2: which bash file names bash-completion's loader
# finds in /usr/local/share/bash-completion/completions.
for file in sb.bash sb; do
  rm -f "$bash_dir/sb" "$bash_dir/sb.bash"
  sb completion generate bash >"$bash_dir/$file"
  if su sbuser -s /bin/bash -c 'source /usr/share/bash-completion/bash_completion
      complete -p sb >/dev/null 2>&1 && exit 71
      if declare -F _comp_load >/dev/null; then _comp_load sb; else _completion_loader sb; fi
      complete -p sb >/dev/null 2>&1'; then
    note "bash-completion loads $bash_dir/$file"
  else
    note "bash-completion does not load $bash_dir/$file"
  fi
done
rm -f "$bash_dir/sb" "$bash_dir/sb.bash"

failures=0
# wait_prompt SOCK: wait up to 10 s for the login shell to draw its prompt
# and settle (2 consecutive identical polls, 50 ms apart) instead of a blind
# sleep 3.
wait_prompt() {
  local sock=$1 prev="" cur stable=0
  for _ in $(seq 200); do
    cur=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
    if [[ $cur =~ [^[:space:]] ]]; then
      if [ "$cur" = "$prev" ]; then
        stable=$((stable + 1))
        [ "$stable" -ge 2 ] && return 0
      else
        stable=0
        prev=$cur
      fi
    fi
    sleep 0.05
  done
}

# wait_pane_settle SOCK PREV MAX_POLLS STEP: wait until pane settles for 2
# consecutive polls after changing from PREV (or after MAX_POLLS if unchanged).
wait_after_input() {
  local sock=$1 prev=$2 cur changed=0 stable=0
  for _ in $(seq 40); do
    sleep 0.02
    cur=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
    if [ "$cur" != "$prev" ]; then
      changed=1
      prev=$cur
      stable=0
    elif [ "$changed" -eq 1 ]; then
      stable=$((stable + 1))
      [ "$stable" -ge 2 ] && break
    fi
  done
}

wait_after_tab() {
  local sock=$1 before=$2 expect_change=$3 first_tab=$4 cur prev=$before changed=0 stable=0 max_polls
  if [ "$expect_change" -eq 1 ]; then
    max_polls=100 # up to 3 s for expected completion to appear and settle
  elif [ "$first_tab" -eq 1 ]; then
    max_polls=20  # 0.60 s on first Tab when completion may lazy-load
  else
    max_polls=12  # 0.36 s for no-change cases (>10x sb's ~15 ms completion)
  fi
  for _ in $(seq "$max_polls"); do
    sleep 0.03
    cur=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
    if [ "$cur" != "$prev" ]; then
      changed=1
      prev=$cur
      stable=0
    elif [ "$changed" -eq 1 ]; then
      stable=$((stable + 1))
      [ "$stable" -ge 2 ] && return 0
    fi
  done
}

# drive SHELL LABEL CASE...: a fresh login shell on its own tmux socket, the
# cases in order (the first Tab is the shell's first completion of sb:
# verification item 1).
drive() {
  local shell=$1 label=$2
  shift 2
  local shell_name n=0 i got want input trimmed_input sock="sb-${label}" cap before expect_change first_tab
  shell_name=$(basename "$shell")
  cap="$home/captured-${shell_name}"
  rm -f "$cap"
  tmux -L "$sock" kill-server 2>/dev/null || true
  tmux -L "$sock" new-session -d -s t -x 200 -y 50 \
    "SB_CAPTURE='$cap' su -w SB_CAPTURE - sbuser -s $shell"
  wait_prompt "$sock"
  for ((i = 0; i < $#; i += 2)); do
    input=${*:i+1:1}
    want=${*:i+2:1}
    trimmed_input=${input%"${input##*[![:space:]]}"}
    before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
    tmux -L "$sock" send-keys -t t -l "$input"
    wait_after_input "$sock" "$before"
    before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
    tmux -L "$sock" send-keys -t t Tab
    expect_change=0
    [ "$want" = "$trimmed_input" ] || expect_change=1
    first_tab=0
    [ "$i" -eq 0 ] && first_tab=1
    wait_after_tab "$sock" "$before" "$expect_change" "$first_tab"
    tmux -L "$sock" send-keys -t t C-x
    n=$((n + 1))
    for _ in $(seq 200); do
      [ "$(wc -l <"$cap" 2>/dev/null || echo 0)" -ge "$n" ] && break
      sleep 0.02
    done
    got=$(sed -n "${n}p" "$cap" 2>/dev/null | sed 's/[[:space:]]*$//')
    if [ "$got" = "$want" ]; then
      echo "PASS: $label: [$input] -> [$got]"
    else
      echo "FAIL: $label: [$input] -> [$got], want [$want]"
      failures=$((failures + 1))
    fi
  done
  tmux -L "$sock" capture-pane -t t -p >"/out/screen-$label.txt"
  tmux -L "$sock" kill-server 2>/dev/null || true
  rm -f "$cap"
}

# drive_shells PREFIX CASE...: runs bash, zsh, and fish concurrently (each on
# its own tmux socket and capture file), replays their PASS/FAIL lines in
# bash, zsh, fish order, and accumulates failures.
drive_shells() {
  local prefix=$1
  shift
  local shells=(/bin/bash /usr/bin/zsh /usr/bin/fish)
  local pids=() logs=() fails=() s name log ffile
  for s in "${shells[@]}"; do
    name=$(basename "$s")
    log="/tmp/drive-${prefix}-${name}.log"
    ffile="/tmp/drive-${prefix}-${name}.fail"
    logs+=("$log")
    fails+=("$ffile")
    (
      failures=0
      drive "$s" "${prefix}-${name}" "$@"
      echo "$failures" >"$ffile"
    ) >"$log" 2>&1 &
    pids+=("$!")
  done
  for i in "${!pids[@]}"; do
    wait "${pids[$i]}" || failures=$((failures + 1))
    cat "${logs[$i]}"
    if [ -f "${fails[$i]}" ]; then
      failures=$((failures + $(cat "${fails[$i]}")))
    fi
    rm -f "${logs[$i]}" "${fails[$i]}"
  done
}


# standin_sb: an invented stand-in for sb-go at /usr/local/bin/sb (never a
# downloaded sb-go): it answers cobra's completion commands, `__complete`
# and `__completeNoDesc` (which sb-go's own bash script calls), with a
# candidate of its own and logs any other run to /tmp/standin-misuse.
standin_sb() {
  cat >/usr/local/bin/sb <<'EOF'
#!/bin/sh
# An invented stand-in for sb-go: cobra's completion protocol, one
# candidate of its own, then cobra's directive line (4: no file names).
case $1 in
  __complete | __completeNoDesc) printf 'version-from-standin\n:4\n' ;;
  *) printf '%s\n' "$*" >>/tmp/standin-misuse ;;
esac
EOF
  chmod 0755 /usr/local/bin/sb
  : >/tmp/standin-misuse
  chmod 0666 /tmp/standin-misuse
}

# sb-rust replacing sb-go (completion spec, "Names" and verification item
# 8): a host sb-go completed on, its sb the stand-in, with sb-go's own
# files for sb (sb-go-written, tests/fixtures/sb-go): its old scripts in
# the legacy directories, which bash-completion reads at startup and
# which call `sb __complete`, and its current files; and its files for a
# retired name, `retired-sb` (invented, no executable). The stand-in
# answers `sb vers<Tab>` first. Then sb-rust replaces /usr/local/bin/sb
# as install.sh does, and `sb completion install` as root writes sb's
# files in place of sb-go's (verification items 2 and 5), removes its old
# scripts (migration, M59) and the retired name's files; `sb vers<Tab>`
# is then sb-rust's, in a new shell, a zsh dump from before included.
standin_sb
mkdir -p /etc/bash_completion.d /usr/share/zsh/vendor-completions "$zsh_dir" "$fish_dir"
cp /check/sb-go/old/legacy-bash/sb /etc/bash_completion.d/sb
cp /check/sb-go/old/legacy-zsh/_sb /usr/share/zsh/vendor-completions/_sb
cp /check/sb-go/current/bash/sb.bash "$bash_dir/sb.bash"
cp /check/sb-go/current/zsh/_sb "$zsh_dir/_sb"
cp /check/sb-go/current/fish/sb.fish "$fish_dir/sb.fish"
printf '# sb-go completion bash retired-sb\ncomplete -F _retired retired-sb\n' >"$bash_dir/retired-sb.bash"
printf '#compdef retired-sb\n# sb-go completion zsh retired-sb\n' >"$zsh_dir/_retired-sb"
printf '# sb-go completion fish retired-sb\ncomplete -c retired-sb\n' >"$fish_dir/retired-sb.fish"
sha256sum "$bash_dir/sb.bash" "$zsh_dir/_sb" "$fish_dir/sb.fish" >/out/sb-go.sha256
drive_shells "sb-go" "sb vers" "sb version-from-standin"
install -m 0755 /check/sb /usr/local/bin/sb
sb completion install >/out/install.txt 2>&1 || fail "completion install: $(cat /out/install.txt)"
for old in /etc/bash_completion.d/sb /usr/share/zsh/vendor-completions/_sb; do
  [ ! -e "$old" ] || fail "$old is still there"
  grep -qx "Removed old completion: $old" /out/install.txt || fail "no line for removing $old"
done
for retired in "$bash_dir/retired-sb.bash" "$zsh_dir/_retired-sb" "$fish_dir/retired-sb.fish"; do
  [ ! -e "$retired" ] || fail "$retired is still there"
  grep -qx "Removed obsolete [a-z]* completion: $retired" /out/install.txt || fail "no line for removing $retired"
done
! sha256sum --quiet -c /out/sb-go.sha256 >/out/sb-go-check.txt 2>&1 || fail "sb-go's files are unchanged"
for file in "$bash_dir/sb.bash" "$zsh_dir/_sb" "$fish_dir/sb.fish"; do
  grep -qx "Installed .* completion: $file" /out/install.txt || fail "no line for $file"
  [ "$(stat -c %a "$file")" = 644 ] || fail "$file is not 0644"
  head -n 2 "$file" | grep -q "^# sb completion [a-z]* sb\$" || fail "$file has no marker"
  grep -q /usr/local/bin/sb "$file" || fail "$file doesn't call /usr/local/bin/sb"
  ! grep -q -e __complete -e sb-go "$file" || fail "$file still has sb-go's text"
done
grep -q "_clap_complete_sb sb\$" "$bash_dir/sb.bash" || fail "sb.bash doesn't register sb"
note "completion install over sb-go: $(wc -l </out/install.txt) lines, sb-go's files replaced"
drive_shells "replaced" "sb vers" "sb version"
[ ! -s /tmp/standin-misuse ] || fail "the stand-in ran other than for completion: $(cat /tmp/standin-misuse)"

# A second name, `invented-sb` (invented; no Saltbox host has one), a
# symlink to sb run as itself: its own files, each calling its own path
# (verification items 2 and 5); a run as sb doesn't write them.
ln -s sb /usr/local/bin/invented-sb
[ ! -e "$zsh_dir/_invented-sb" ] || fail "sb's install wrote invented-sb's file"
invented-sb completion install >/out/install-invented.txt 2>&1 ||
  fail "invented-sb completion install: $(cat /out/install-invented.txt)"
for file in "$bash_dir/invented-sb.bash" "$zsh_dir/_invented-sb" "$fish_dir/invented-sb.fish"; do
  grep -qx "Installed .* completion: $file" /out/install-invented.txt || fail "no line for $file"
  [ "$(stat -c %a "$file")" = 644 ] || fail "$file is not 0644"
  head -n 2 "$file" | grep -q "^# sb completion [a-z]* invented-sb\$" || fail "$file has no marker"
  grep -q /usr/local/bin/invented-sb "$file" || fail "$file doesn't call /usr/local/bin/invented-sb"
done
note "completion install as invented-sb: $(wc -l </out/install-invented.txt) lines"

# One login shell of the user's in tmux; type each case, press Tab once,
# then Ctrl-X: ~/captured gets the line as completion left it.
cases=()
add() { cases+=("$1" "$2"); }
add "sb vers" "sb version"
add "sb --c" "sb --color"
add "sb install --no-c" "sb install --no-cache"
add "sb install plex --no-c" "sb install plex --no-cache"
add "sb install so" "sb install sonarr"
add "sb install plex p" "sb install plex p"
add "sb install plex,so" "sb install plex,sonarr"
add "sb install plex,radarr,so" "sb install plex,radarr,sonarr"
add "sb install plex, so" "sb install plex, sonarr"
add "sb install sandbox-p" "sb install sandbox-plex"
add "sb install --extra-vars so" "sb install --extra-vars so"
add "sb install --skip-tags so" "sb install --skip-tags so"
add "sb install --extra-vars=so" "sb install --extra-vars=so"
add "sb install --extra-vars \"x=y z\" so" "sb install --extra-vars \"x=y z\" sonarr"
add "sb install \"plex\" p" "sb install \"plex\" p"
# Hidden commands and flags are never offered, whatever the prefix (spec,
# "Hidden commands and flags are never offered"); a shown command's
# hidden alias still completes.
for typed in "sb self" "sb comp" "sb setu" "sb gh" "sb update-" "sb rest" \
  "sb self-update" "sb help self" "sb announcements p" "sb update --skip-g" \
  "sb update --verify" "sb update --verb" "sb install --force" \
  "sb completion install --a"; do
  add "$typed" "$typed"
done
add "sb edit accounts." "sb edit accounts.yml"
# An empty word where only flags fit gets nothing, so no `--` is inserted
# (spec, difference 6). Bash falls back to file names (bashdefault), and
# by now the home holds two (sofile, captured), so nothing is inserted.
for typed in "sb update " "sb version " "sb branch " "sb docker restart "; do
  add "$typed" "${typed% }"
done

# An open quote: bash's readline takes the quote off the word, completes
# it and closes the quote; zsh and fish pass the quote to sb, which
# offers nothing (sb-go's rule for fish's unparsed quote).
quoted() {
  if [ "$1" = bash ]; then
    printf '%s\n' "sb install 'plex, so" "sb install 'plex, sonarr'" \
      "sb install \"plex, so" "sb install \"plex, sonarr\""
  else
    printf '%s\n' "sb install 'plex, so" "sb install 'plex, so" \
      "sb install \"plex, so" "sb install \"plex, so"
  fi
}

main_pids=()
main_logs=()
main_fails=()
for shell in /bin/bash /usr/bin/zsh /usr/bin/fish; do
  name=$(basename "$shell")
  log="/tmp/drive-main-${name}.log"
  ffile="/tmp/drive-main-${name}.fail"
  main_logs+=("$log")
  main_fails+=("$ffile")
  (
    failures=0
    mapfile -t open < <(quoted "$name")
    drive "$shell" "$name" "${cases[@]}" "${open[@]}"
    # A fresh shell whose first Tab is a tag (item 1 for zsh's autoload).
    drive "$shell" "$name-first-tag" "sb install so" "sb install sonarr"
    # The second name's own file, its first Tab included (item 2).
    drive "$shell" "$name-invented" "invented-sb vers" "invented-sb version" \
      "invented-sb install plex,so" "invented-sb install plex,sonarr"
    echo "$failures" >"$ffile"
  ) >"$log" 2>&1 &
  main_pids+=("$!")
done
for i in "${!main_pids[@]}"; do
  wait "${main_pids[$i]}" || failures=$((failures + 1))
  cat "${main_logs[$i]}"
  if [ -f "${main_fails[$i]}" ]; then
    failures=$((failures + $(cat "${main_fails[$i]}")))
  fi
  rm -f "${main_logs[$i]}" "${main_fails[$i]}"
done

# zsh's dump rebuilt after a completion (clap #6566): in one login shell,
# complete sb, then rebuild ~/.zcompdump as a later compinit does; a new
# login shell must still complete sb from that dump, its first Tab
# included. clap's stub alone would have remapped sb to a function no
# file defines.
# wait_for TEST...: up to 10 s for the test to hold.
wait_for() {
  for _ in $(seq 100); do
    "$@" && return 0
    sleep 0.1
  done
  return 1
}
captured_lines() { [ "$(wc -l <"$home/captured" 2>/dev/null || echo 0)" -ge "$1" ]; }

zsh_dump_rebuild() {
  local sock="sb-zsh-dump" before
  rm -f "$home/captured" "$home/mapping" "$home"/.zcompdump*
  tmux -L "$sock" kill-server 2>/dev/null || true
  tmux -L "$sock" new-session -d -s t -x 200 -y 50 "su - sbuser -s /usr/bin/zsh"
  wait_prompt "$sock"
  before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
  tmux -L "$sock" send-keys -t t -l "sb vers"
  wait_after_input "$sock" "$before"
  before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
  tmux -L "$sock" send-keys -t t Tab
  wait_after_tab "$sock" "$before" 1 1
  tmux -L "$sock" send-keys -t t C-x
  wait_for captured_lines 1 || true
  # shellcheck disable=SC2016 # zsh expands it, in the user's shell
  tmux -L "$sock" send-keys -t t -l 'rm -f ~/.zcompdump*; compinit; print -r -- "${_comps[sb]}" >~/mapping; exit'
  tmux -L "$sock" send-keys -t t Enter
  wait_for test -s "$home/mapping" || true
  tmux -L "$sock" kill-server 2>/dev/null || true
  tmux -L "$sock" new-session -d -s t -x 200 -y 50 "su - sbuser -s /usr/bin/zsh"
  wait_prompt "$sock"
  before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
  tmux -L "$sock" send-keys -t t -l "sb vers"
  wait_after_input "$sock" "$before"
  before=$(tmux -L "$sock" capture-pane -p -t t 2>/dev/null || true)
  tmux -L "$sock" send-keys -t t Tab
  wait_after_tab "$sock" "$before" 1 1
  tmux -L "$sock" send-keys -t t C-x
  wait_for captured_lines 2 || true
  tmux -L "$sock" capture-pane -t t -p >/out/screen-zsh-dump.txt
  tmux -L "$sock" kill-server 2>/dev/null || true
  local mapping got
  mapping=$(cat "$home/mapping" 2>/dev/null) || true
  got=$(sed 's/[[:space:]]*$//' "$home/captured" 2>/dev/null | tr '\n' '|') || true
  if [ "$mapping" = _sb ] && [ "$got" = "sb version|sb version|" ] &&
    grep -q "^'sb' '_sb'" "$home"/.zcompdump*; then
    echo "PASS: zsh-dump: sb stays _sb through a rebuilt dump; [$got]"
  else
    echo "FAIL: zsh-dump: mapping [$mapping], lines [$got], dump: $(grep "^'sb'" "$home"/.zcompdump* 2>/dev/null)"
    failures=$((failures + 1))
  fi
}
zsh_dump_rebuild

# bash's descriptions (spec, "Descriptions in bash"): listed only when
# readline lists, never inserted. Each case is a fresh login shell with
# its own ~/.inputrc (after /etc/inputrc), a fixed prompt and the tmux
# window's width; the keys are sent one by one, the screen saved after
# the last, then Ctrl-X saves the line (under ble.sh, the screen's prompt
# line is read instead: ble.sh owns the editing).
cp "$home/.bashrc" "$home/.bashrc.base"
had_inputrc=no
[ ! -e "$home/.inputrc" ] || { had_inputrc=yes; cp "$home/.inputrc" "$home/.inputrc.base"; }
# settle: up to 5 s for the screen to stay the same for 0.3 s.
settle() {
  local prev cur stable=0
  prev=$(tmux capture-pane -p -t t 2>/dev/null)
  for _ in $(seq 100); do
    sleep 0.05
    cur=$(tmux capture-pane -p -t t 2>/dev/null)
    if [ "$cur" = "$prev" ]; then
      stable=$((stable + 1))
      [ "$stable" -ge 6 ] && return 0
    else
      stable=0
      prev=$cur
    fi
  done
  return 1
}
# listing LABEL WIDTH INPUTRC BLESH TEXT KEY...: sets $screen and $line.
listing() {
  local label=$1 width=$2 inputrc=$3 blesh=$4 text=$5
  shift 5
  rm -f "$home/captured"
  # shellcheck disable=SC2016 # readline's own $include, literal
  printf '$include /etc/inputrc\n%b' "$inputrc" >"$home/.inputrc"
  {
    # shellcheck disable=SC2016 # bash expands them, in the user's shell
    [ "$blesh" = no ] || echo '[[ $- == *i* ]] && source /usr/local/share/blesh/ble.sh --noattach'
    cat "$home/.bashrc.base"
    echo "PS1='PROMPT> '"
    # shellcheck disable=SC2016 # bash expands it, in the user's shell
    [ "$blesh" = no ] || echo '[[ ${BLE_VERSION-} ]] && ble-attach'
  } >"$home/.bashrc"
  chown sbuser:sbuser "$home/.inputrc" "$home/.bashrc"
  tmux kill-server 2>/dev/null || true
  tmux new-session -d -s t -x "$width" -y 40 "su - sbuser -s /bin/bash"
  wait_for sh -c 'tmux capture-pane -p -t t | grep -q "^PROMPT>"' || true
  settle || true
  tmux send-keys -t t -l "$text"
  settle || true
  local k
  for k in "$@"; do
    tmux send-keys -t t "$k"
    settle || true
  done
  screen=$(tmux capture-pane -p -t t)
  printf '%s\n' "$screen" >"/out/screen-bash-$label.txt"
  if [ "$blesh" = no ]; then
    tmux send-keys -t t C-x
    wait_for captured_lines 1 || true
    line=$(sed -n 1p "$home/captured" 2>/dev/null | sed 's/[[:space:]]*$//')
  else
    line=$(printf '%s\n' "$screen" | grep '^PROMPT>' | tail -n 1 | sed 's/[[:space:]]*$//')
  fi
  tmux kill-server 2>/dev/null || true
}
# check LABEL CONDITION...: PASS or FAIL with the screen.
check() {
  local label=$1
  shift
  if "$@"; then
    echo "PASS: bash-$label"
  else
    echo "FAIL: bash-$label: [$line] $(tr '\n' '|' <"/out/screen-bash-$label.txt")"
    failures=$((failures + 1))
  fi
}
has() { grep -qF -- "$1" <<<"$screen"; }
line_is() { [ "$line" = "$1" ]; }
no_paren_line() { [[ $line != *"("* ]]; }
# fits WIDTH: no screen line wider than WIDTH less one; the ellipsis is
# one column (and three bytes, which mawk's length counts).
fits() { ! awk -v w="$1" 'length > w - 1 { bad = 1 } END { exit !bad }' <<<"${screen//…/.}"; }

start_desc='start  (Start Docker containers managed by Saltbox)'
stop_desc='stop   (Stop Docker containers managed by Saltbox)'
# The second Tab lists, with descriptions; the line keeps the name.
listing list 80 '' no 'sb docker s' Tab Tab Tab
check list has "$start_desc"
check list-stop has "$stop_desc"
check list-line line_is 'sb docker st'
# A single match inserts the name, with no description anywhere.
listing single 80 '' no 'sb up' Tab
check single line_is 'sb update'
check single-screen bash -c '! grep -qF "(Update" "/out/screen-bash-single.txt"'
# menu-complete cycles through the names alone.
listing menu 80 'TAB: menu-complete\n' no 'sb docker s' Tab
check menu line_is 'sb docker start'
listing menu-2 80 'TAB: menu-complete\n' no 'sb docker s' Tab Tab
check menu-2 line_is 'sb docker stop'
# show-all-if-ambiguous lists with descriptions on the first Tab and
# extends the word to the common prefix only.
listing saa 80 'set show-all-if-ambiguous on\n' no 'sb docker s' Tab
check saa has "$start_desc"
check saa-line line_is 'sb docker st'
# A narrow terminal: at 40 columns update's flags get no room for 20
# columns of description (the longest name is 18), so names; at 60 the
# descriptions are cut to fit 59 columns.
listing narrow 40 '' no 'sb update --' Tab Tab
check narrow has '--skip-self-update'
check narrow-plain bash -c '! grep -qF "  (" "/out/screen-bash-narrow.txt"'
listing narrow-60 60 '' no 'sb update --' Tab Tab
check narrow-60 has '--skip-self-update  (Skip CLI self-update check)'
check narrow-60-cut has '…)'
check narrow-60-fits fits 60
# install's tags have no help: a grid of names, and no flags on an empty
# word (spec, difference 6).
listing install 80 '' no 'sb install ' Tab Tab
check install has 'plex'
check install-plain bash -c '! grep -qF "  (" "/out/screen-bash-install.txt"'
check install-no-flags bash -c '! grep -qF -- "--no-cache" "/out/screen-bash-install.txt"'
# The commands alone on an empty word, help among them; the flags after
# a `-`.
listing root 120 '' no 'sb ' Tab Tab
check root grep -qE 'version +\(' "/out/screen-bash-root.txt"
check root-help grep -qE '(^| )help +\(' "/out/screen-bash-root.txt"
check root-no-flags bash -c '! grep -qF -- "--color" "/out/screen-bash-root.txt"'
listing dash 80 '' no 'sb -' Tab Tab
check dash has '--color'
# ble.sh calls completion with COMP_TYPE 9: names, never a description in
# the line (cobra's rule put them there). Wait for the background build.
if wait "$blesh_pid"; then
  note "ble.sh $(git -C /tmp/ble.sh rev-parse --short HEAD)"
  listing blesh 80 '' yes 'sb docker s' Tab Tab Tab
  check blesh no_paren_line
  check blesh-line bash -c "grep -q '^PROMPT> sb docker st' /out/screen-bash-blesh.txt"
  listing blesh-single 80 '' yes 'sb up' Tab
  check blesh-single bash -c "grep -q '^PROMPT> sb update' /out/screen-bash-blesh-single.txt"
  check blesh-single-paren no_paren_line
else
  echo "FAIL: bash-blesh: ble.sh didn't build (/out/blesh.log)"
  failures=$((failures + 1))
fi
cp "$home/.bashrc.base" "$home/.bashrc"
if [ "$had_inputrc" = yes ]; then cp "$home/.inputrc.base" "$home/.inputrc"; else rm -f "$home/.inputrc"; fi
chown sbuser:sbuser "$home/.bashrc"

# sb install <Tab> with no, a corrupt and an empty tag cache: only flags
# would fit, so nothing is inserted (spec, difference 6). With two
# invented tags sharing a prefix, the shell inserts that prefix: no flag
# is in the list to stop it.
cp /srv/git/saltbox/cache.json /out/cache.json
for kind in missing corrupt empty shared; do
  want="sb install"
  case $kind in
    missing) rm -f /srv/git/saltbox/cache.json ;;
    corrupt) printf '{"/srv/git/saltbox": {"tags": ["plex",' >/srv/git/saltbox/cache.json ;;
    empty) : >/srv/git/saltbox/cache.json ;;
    shared)
      printf '{"/srv/git/saltbox": {"commit": "a", "tags": ["tagone", "tagtwo"]}}' >/srv/git/saltbox/cache.json
      want="sb install tag" ;;
  esac
  # The first case leaves ~/captured-<shell>, so bash's file fallback has two
  # names and inserts none.
  cache_pids=()
  cache_logs=()
  cache_fails=()
  for shell in /bin/bash /usr/bin/zsh /usr/bin/fish; do
    name=$(basename "$shell")
    log="/tmp/drive-cache-${kind}-${name}.log"
    ffile="/tmp/drive-cache-${kind}-${name}.fail"
    cache_logs+=("$log")
    cache_fails+=("$ffile")
    (
      failures=0
      drive "$shell" "${name}-cache-${kind}" "sb vers" "sb version" \
        "sb install " "$want"
      echo "$failures" >"$ffile"
    ) >"$log" 2>&1 &
    cache_pids+=("$!")
  done
  for i in "${!cache_pids[@]}"; do
    wait "${cache_pids[$i]}" || failures=$((failures + 1))
    cat "${cache_logs[$i]}"
    if [ -f "${cache_fails[$i]}" ]; then
      failures=$((failures + $(cat "${cache_fails[$i]}")))
    fi
    rm -f "${cache_logs[$i]}" "${cache_fails[$i]}"
  done
done
install -m 0644 /out/cache.json /srv/git/saltbox/cache.json

# A missing, unexecutable or failing completer prints nothing at Tab, and
# fish never takes a failing one's stdout as a candidate (spec, "A failing
# sb prints nothing at Tab"). The second name's files call
# /usr/local/bin/invented-sb, so that path is replaced; sb itself stays.
for kind in missing noexec failing; do
  rm -f /usr/local/bin/invented-sb
  case $kind in
    missing) ;;
    noexec) printf '#!/bin/sh\necho plex\n' >/usr/local/bin/invented-sb; chmod 0644 /usr/local/bin/invented-sb ;;
    failing)
      printf '#!/bin/sh\necho "Error: something broke"\necho "stderr: broken" >&2\nexit 1\n' >/usr/local/bin/invented-sb
      chmod 0755 /usr/local/bin/invented-sb ;;
  esac
  comp_pids=()
  comp_logs=()
  comp_fails=()
  for shell in /bin/bash /usr/bin/zsh /usr/bin/fish; do
    label=$(basename "$shell")-completer-$kind
    log="/tmp/drive-${label}.log"
    ffile="/tmp/drive-${label}.fail"
    comp_logs+=("$log")
    comp_fails+=("$ffile")
    word=pl
    [ "$kind" != failing ] || word=so
    (
      failures=0
      drive "$shell" "$label" "invented-sb up" "invented-sb up" "invented-sb install $word" \
        "invented-sb install $word" "invented-sb install " "invented-sb install"
      if grep -Eiq 'no such file|permission denied|unknown command|not executable|stderr: broken|error' "/out/screen-$label.txt"; then
        echo "FAIL: $label: the screen shows the completer's failure: $(tr '\n' '|' <"/out/screen-$label.txt")"
        failures=$((failures + 1))
      else
        echo "PASS: $label: nothing on the screen"
      fi
      echo "$failures" >"$ffile"
    ) >"$log" 2>&1 &
    comp_pids+=("$!")
  done
  for i in "${!comp_pids[@]}"; do
    wait "${comp_pids[$i]}" || failures=$((failures + 1))
    cat "${comp_logs[$i]}"
    if [ -f "${comp_fails[$i]}" ]; then
      failures=$((failures + $(cat "${comp_fails[$i]}")))
    fi
    rm -f "${comp_logs[$i]}" "${comp_fails[$i]}"
  done
done
ln -sf sb /usr/local/bin/invented-sb

# sb under another name beside sb-go (completion spec, "Names" and
# verification item 7): sb as a copy /usr/local/bin/sb2 and as a symlink
# /usr/local/bin/sb3 to a build whose file is named sb, next to an
# invented stand-in for sb-go at /usr/local/bin/sb (never a downloaded
# sb-go) with completion files of its own. The stand-in answers cobra's
# `__complete` with a candidate of its own and logs any other run.
another_name() {
  local file name shell
  rm -f /usr/local/bin/invented-sb
  for file in sb invented-sb; do
    rm -f "${bash_dir:?}/$file.bash" "${zsh_dir:?}/_$file" "${fish_dir:?}/$file.fish"
  done
  standin_sb
  # Its files carry sb-go's marker, so sb's cleanup recognises them and
  # has to keep them for a live sb; each completes the current word only.
  cat >"$bash_dir/sb.bash" <<'EOF'
# sb-go completion bash sb
_standin_sb() {
    local IFS=$'\n'
    COMPREPLY=($(sb __complete "${COMP_WORDS[COMP_CWORD]}" | grep -v '^:'))
}
complete -F _standin_sb sb
EOF
  cat >"$zsh_dir/_sb" <<'EOF'
#compdef sb
# sb-go completion zsh sb
local -a reply
reply=("${(@f)$(sb __complete "${words[CURRENT]}")}")
compadd -- ${reply:#:*}
EOF
  cat >"$fish_dir/sb.fish" <<'EOF'
# sb-go completion fish sb
complete -c sb -f -a '(sb __complete (commandline -ct) | string match -v -- ":*")'
EOF
  chmod 0644 "$bash_dir/sb.bash" "$zsh_dir/_sb" "$fish_dir/sb.fish"
  sha256sum "$bash_dir/sb.bash" "$zsh_dir/_sb" "$fish_dir/sb.fish" >/out/standin.sha256
  mkdir -p /opt/sbr
  install -m 0755 /check/sb /usr/local/bin/sb2
  install -m 0755 /check/sb /opt/sbr/sb
  ln -s /opt/sbr/sb /usr/local/bin/sb3
  echo 'sbuser ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/sbuser
  chmod 0440 /etc/sudoers.d/sbuser
  rm -f "${home:?}"/.zcompdump*

  # kept LABEL: the stand-in's files as they were, byte for byte.
  kept() {
    if sha256sum --quiet -c /out/standin.sha256 >"/out/standin-$1.txt" 2>&1; then
      echo "PASS: names-$1: the stand-in's files are unchanged"
    else
      echo "FAIL: names-$1: the stand-in's files changed: $(tr '\n' '|' <"/out/standin-$1.txt")"
      failures=$((failures + 1))
    fi
  }
  # own LABEL NAME PATH: NAME's three files, each calling PATH.
  own() {
    local f ok=yes
    for f in "$bash_dir/$2.bash" "$zsh_dir/_$2" "$fish_dir/$2.fish"; do
      grep -q "$3" "$f" 2>/out/own-grep.txt || ok=no
    done
    if [ "$ok" = yes ]; then
      echo "PASS: names-$1: $2's files call $3"
    else
      echo "FAIL: names-$1: $2's files are missing or don't call $3"
      failures=$((failures + 1))
    fi
  }
  # As root, then as the user through the root relaunch (sudo), each
  # name's files removed first so the run has to write them again.
  for name in sb2 sb3; do
    if "$name" completion install >"/out/names-$name-root.txt" 2>&1; then
      echo "PASS: names-$name-root: completion install"
    else
      echo "FAIL: names-$name-root: completion install: $(tr '\n' '|' <"/out/names-$name-root.txt")"
      failures=$((failures + 1))
    fi
    kept "$name-root"
    own "$name-root" "$name" "/usr/local/bin/$name"
    rm -f "${bash_dir:?}/${name:?}.bash" "${zsh_dir:?}/_${name:?}" "${fish_dir:?}/${name:?}.fish"
    if su - sbuser -c "$name completion install" >"/out/names-$name-user.txt" 2>&1; then
      echo "PASS: names-$name-user: completion install through sudo"
    else
      echo "FAIL: names-$name-user: completion install through sudo: $(tr '\n' '|' <"/out/names-$name-user.txt")"
      failures=$((failures + 1))
    fi
    kept "$name-user"
    own "$name-user" "$name" "/usr/local/bin/$name"
  done
  # Under a sudoers rule naming sb's file without SETENV or arguments,
  # the relaunch with the name handed over still runs (sudoers allows
  # any arguments there; a preserved variable would be refused).
  useradd -m -s /bin/bash sbnarrow
  echo 'sbnarrow ALL=(root) NOPASSWD: /opt/sbr/sb' >/etc/sudoers.d/sbnarrow
  chmod 0440 /etc/sudoers.d/sbnarrow
  rm -f "${bash_dir:?}/sb3.bash" "${zsh_dir:?}/_sb3" "${fish_dir:?}/sb3.fish"
  if su - sbnarrow -c "sb3 completion install" >/out/names-sb3-narrow.txt 2>&1; then
    echo "PASS: names-sb3-narrow: completion install through a rule naming /opt/sbr/sb"
  else
    echo "FAIL: names-sb3-narrow: completion install through a rule naming /opt/sbr/sb: $(tr '\n' '|' </out/names-sb3-narrow.txt)"
    failures=$((failures + 1))
  fi
  kept sb3-narrow
  own sb3-narrow sb3 /usr/local/bin/sb3
  drive_shells "names" "sb2 vers" "sb2 version" \
    "sb3 vers" "sb3 version" "sb vers" "sb version-from-standin"

  # clap's documented way, a stub printed by SB_COMPLETE and sourced in
  # the user's rc file: sb2 completes, sb stays the stand-in's. sb2's and
  # sb3's installed files are removed first, so only the stub can
  # complete sb2.
  for name in sb2 sb3; do
    rm -f "${bash_dir:?}/${name:?}.bash" "${zsh_dir:?}/_${name:?}" "${fish_dir:?}/${name:?}.fish"
  done
  cp "$home/.bashrc" "$home/.bashrc.names"
  cp "$home/.zshrc" "$home/.zshrc.names"
  cp "$home/.config/fish/config.fish" "$home/config.fish.names"
  echo 'source <(SB_COMPLETE=bash sb2)' >>"$home/.bashrc"
  echo 'source <(SB_COMPLETE=zsh sb2)' >>"$home/.zshrc"
  echo 'SB_COMPLETE=fish sb2 | source' >>"$home/.config/fish/config.fish"
  rm -f "${home:?}"/.zcompdump*
  drive_shells "names-sourced" "sb2 vers" "sb2 version" \
    "sb vers" "sb version-from-standin"
  cp "$home/.bashrc.names" "$home/.bashrc"
  cp "$home/.zshrc.names" "$home/.zshrc"
  cp "$home/config.fish.names" "$home/.config/fish/config.fish"
  kept sourced
  if [ -s /tmp/standin-misuse ]; then
    echo "FAIL: names-misuse: the stand-in ran other than for completion: $(tr '\n' '|' </tmp/standin-misuse)"
    failures=$((failures + 1))
  else
    echo "PASS: names-misuse: the stand-in only ran for completion"
  fi
}
another_name

[ "$failures" -eq 0 ] || fail "$failures case(s) failed"
echo "RESULT: $rel: passed"
