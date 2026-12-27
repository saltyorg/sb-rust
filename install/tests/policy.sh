#!/usr/bin/env bash
# install.sh's policy, in process (ops spec, Testing Strategy, "install
# script"; sb-go's scripts/test-install-os-policy.sh rebuilt): the script
# is sourced, which runs nothing (its own `return` test), and every step that
# changes the host is replaced by one that records its call, so each case
# shows what ran before a refusal and that nothing changed. Cases: the
# release lists (fresh and --repair), an existing Saltbox root, the
# options (-b as one argument to `sb setup`, -v not passed, a missing -b
# value, an unknown option, -h), `sb setup`'s stdin and exit code, the
# tag from the proxy or GitHub (an invalid one refused, a broken
# transfer's partial body never parsed; the release JSON parsed, never
# matched as text; the channel's asset's digest, a proxy answer without
# one asked of GitHub, a release without one refused), the required
# commands, the pinned download URL, curl's https-only flags, the
# downloaded file's checks (size, its SHA-256 against the digest before
# anything parses it or it is made executable, ELF, the version line on
# stdout matching the tag, stderr aside), --repair's refusal of an older
# release, and the staging under a mktemp name.
#
#   install/tests/policy.sh
#
# Run only in a throwaway container (install/tests/containers.sh does):
# the cases stub every change, but the script is a root installer and is
# never run on a host. Its last line is `PASS: ...`.
set -euo pipefail
shopt -s inherit_errexit

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
script="$here/../install.sh"

# The production functions; sourced, the script runs nothing.
# shellcheck source=install/install.sh
source "$script"
trap - EXIT

root=$(mktemp -d)
# shellcheck disable=SC2317 # called by the EXIT trap
cleanup_test() { rm -rf "$root"; }
trap cleanup_test EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# `$1` is a line of the file `$2`.
has_line() { grep -Fxq -- "$1" "$2"; }

# A case's world under $root/$1: an os-release naming VERSION_ID $2, an
# empty trace, a sentinel standing for the installed binary, no Saltbox
# root. Prints the case directory.
world() {
  local dir="$root/$1"
  mkdir -p "$dir"
  printf 'ID=ubuntu\nVERSION_ID="%s"\n' "$2" >"$dir/os-release"
  : >"$dir/trace"
  printf 'original-binary\n' >"$dir/installed-binary"
  printf '%s\n' "$dir"
}

# main in a subshell on the world `$1`, every changing step stubbed; the
# options are the rest. Its status, stdout and stderr go to the world.
run_main() {
  local dir="$1"
  shift
  local status=0
  (
    OS_RELEASE_FILE="$dir/os-release"
    SALTBOX_ROOT="$dir/saltbox"
    INSTALL_PATH="$dir/installed-sb"
    LOG_DIR="$dir/logs"
    TEMP_DIR=""
    trace() { echo "$1" >>"$dir/trace"; }
    check_privileges() { trace check_privileges; }
    detect_platform() { trace detect_platform; }
    check_dependencies() { trace check_dependencies; }
    initialize_temp_dir() {
      trace initialize_temp_dir
      TEMP_DIR="$dir/installer-temp"
    }
    init_log() { trace init_log; }
    get_latest_version() {
      trace get_latest_version
      echo "v9.9.9"
    }
    download_binary() {
      trace download_binary
      echo "$dir/fake-download"
    }
    verify_binary() { trace verify_binary; }
    install_binary() {
      trace install_binary
      printf 'installed-binary\n' >"$dir/installed-binary"
    }
    run_setup() { trace run_setup; }
    parse_args "$@"
    main
  ) >"$dir/stdout" 2>"$dir/stderr" || status=$?
  echo "$status" >"$dir/status"
}

# The world `$1` ended with status `$2`.
status_is() {
  local got
  got=$(cat "$1/status")
  [[ $got == "$2" ]] || fail "$1: status $got, want $2; stderr: $(tr '\n' ' ' <"$1/stderr")"
}

# Nothing past the checks ran in the world `$1`, and the binary is the
# original; its stderr holds `$2`.
refused_before_changes() {
  local entry
  for entry in check_dependencies initialize_temp_dir init_log get_latest_version download_binary \
    verify_binary install_binary run_setup; do
    if has_line "$entry" "$1/trace"; then
      fail "$1 ran $entry before refusing"
    fi
  done
  has_line original-binary "$1/installed-binary" || fail "$1 changed the binary"
  grep -Fq -- "$2" "$1/stderr" || fail "$1: no '$2' in: $(tr '\n' ' ' <"$1/stderr")"
}

# Every step ran in the world `$1`, setup as `$2` says (yes or no).
ran_through() {
  local entry
  for entry in check_privileges detect_platform check_dependencies initialize_temp_dir \
    init_log get_latest_version download_binary verify_binary install_binary; do
    has_line "$entry" "$1/trace" || fail "$1 didn't run $entry"
  done
  has_line installed-binary "$1/installed-binary" || fail "$1 didn't install"
  if [[ $2 == yes ]]; then
    has_line run_setup "$1/trace" || fail "$1 didn't run setup"
  elif has_line run_setup "$1/trace"; then
    fail "$1 ran setup"
  fi
}

# sb-go's release cases: setup's list for a fresh install, the runtime
# list for --repair, both refused before anything changes.
d=$(world ubuntu-22-fresh 22.04)
run_main "$d"
status_is "$d" 1
refused_before_changes "$d" "Unsupported Ubuntu version for fresh installation: 22.04"
d=$(world ubuntu-22-repair 22.04)
run_main "$d" --repair
status_is "$d" 0
ran_through "$d" no
d=$(world ubuntu-20-fresh 20.04)
run_main "$d"
status_is "$d" 1
refused_before_changes "$d" "Unsupported Ubuntu version for fresh installation: 20.04"
d=$(world ubuntu-20-repair 20.04)
run_main "$d" --repair
status_is "$d" 1
refused_before_changes "$d" "Unsupported Ubuntu version for repair: 20.04"
for rel in 24.04 26.04; do
  d=$(world "ubuntu-$rel-fresh" "$rel")
  run_main "$d"
  status_is "$d" 0
  ran_through "$d" yes
done
d=$(world debian 12)
sed -i 's/^ID=ubuntu/ID=debian/' "$d/os-release"
run_main "$d"
status_is "$d" 1
refused_before_changes "$d" "Unsupported Linux distribution: debian"

# An existing Saltbox root (a directory, or a dangling symlink) is
# refused, except with --repair, which only restores sb.
d=$(world existing 24.04)
mkdir "$d/saltbox"
run_main "$d"
status_is "$d" 1
refused_before_changes "$d" "already exists"
d=$(world existing-link 24.04)
ln -s "$d/nowhere" "$d/saltbox"
run_main "$d"
status_is "$d" 1
refused_before_changes "$d" "already exists"
d=$(world existing-repair 24.04)
mkdir "$d/saltbox"
run_main "$d" --repair
status_is "$d" 0
ran_through "$d" no

# Options: a missing -b value and an unknown option fail before anything
# runs; -h prints the usage and exits 0.
for args in "-b" "-b -v" "-b --repair"; do
  d=$(world "no-branch${args// /}" 24.04)
  # shellcheck disable=SC2086 # the case's options, split
  run_main "$d" $args
  status_is "$d" 1
  grep -Fq -- "-b needs a branch name" "$d/stderr" || fail "no-branch $args: $(cat "$d/stderr")"
  [[ ! -s $d/trace ]] || fail "no-branch $args ran: $(tr '\n' ' ' <"$d/trace")"
done
d=$(world unknown 24.04)
run_main "$d" --bogus
status_is "$d" 1
grep -Fq -- "Unknown option: --bogus" "$d/stderr" || fail "unknown: $(cat "$d/stderr")"
[[ ! -s $d/trace ]] || fail "unknown ran: $(tr '\n' ' ' <"$d/trace")"
d=$(world help 24.04)
run_main "$d" -h
status_is "$d" 0
grep -Fq -- "-b <branch>" "$d/stdout" || fail "help: $(cat "$d/stdout")"
[[ ! -s $d/trace ]] || fail "help ran: $(tr '\n' ' ' <"$d/trace")"

# run_setup: `sb setup -b <branch>`, the branch one argument, -v not
# passed, stdin /dev/null (never the piped script), stdout and stderr
# the script's own (a terminal when the case runs under one), and sb's
# exit code passed on.
stub_sb() {
  local dir="$1" code="$2"
  cat >"$dir/sb" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$@" >'$dir/argv'
readlink /proc/self/fd/0 >'$dir/stdin'
terminal=no
if [ -t 1 ] && [ -t 2 ]; then terminal=yes; fi
echo "\$terminal" >'$dir/terminal'
exit $code
EOF
  chmod +x "$dir/sb"
}
d=$(world setup-args 24.04)
stub_sb "$d" 0
status=0
(
  parse_args -v -b "my branch"
  INSTALL_PATH="$d/sb"
  run_setup
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 0 ]] || fail "setup-args: status $status; $(cat "$d/stderr")"
[[ $(cat "$d/argv") == $'setup\n-b\nmy branch' ]] || fail "setup-args: argv $(cat "$d/argv")"
[[ $(cat "$d/stdin") == /dev/null ]] || fail "setup-args: stdin $(cat "$d/stdin")"
if [[ ${SB_INSTALL_TEST_TERMINAL:-} == yes ]]; then
  # Under script(1) this test's stdout and stderr are a terminal: run
  # without redirecting them, sb setup gets them as they are.
  d=$(world setup-terminal 24.04)
  stub_sb "$d" 0
  (
    parse_args
    INSTALL_PATH="$d/sb"
    run_setup
  )
  [[ $(cat "$d/terminal") == yes ]] || fail "setup-terminal: sb setup wasn't on the terminal"
fi
d=$(world setup-default 24.04)
stub_sb "$d" 0
(
  parse_args
  INSTALL_PATH="$d/sb"
  run_setup
) >"$d/stdout" 2>"$d/stderr"
[[ $(cat "$d/argv") == $'setup\n-b\nmaster' ]] || fail "setup-default: argv $(cat "$d/argv")"
d=$(world setup-fails 24.04)
stub_sb "$d" 3
status=0
(
  parse_args
  INSTALL_PATH="$d/sb"
  run_setup
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 3 ]] || fail "setup-fails: status $status, want sb's 3"
grep -Fq "Setup command failed" "$d/stderr" || fail "setup-fails: $(cat "$d/stderr")"

# The tag: the proxy's JSON, else GitHub's (spaced) JSON; a tag that
# isn't a version is refused. Stand-in curl and wget on PATH record
# their arguments and print what the case gives them, then exit with the
# case's status for that source (0 by default; a transfer that breaks
# after part of the body arrived prints it and exits non-zero, as curl's
# 18 and wget's 4 do; a failing one says so on stderr, as curl -sS and
# wget -nv do).
# The bodies are files, $dir/proxy.body and $dir/github.body, which a
# case can replace.
# An invented asset digest: `sha256:` and the SHA-256 of the text `$1`.
digest_of() { printf 'sha256:%s' "$(printf '%s' "$1" | sha256sum | cut -d' ' -f1)"; }
# A release's JSON object: tag `$1`, its beta and stable assets (the beta
# one listed first) with the digests of `beta-$1` and `stable-$1`.
release_json() {
  printf '{"tag_name":"%s","assets":[{"name":"sb_linux_amd64_beta","digest":"%s"},{"name":"sb_linux_amd64","digest":"%s"}]}' \
    "$1" "$(digest_of "beta-$1")" "$(digest_of "stable-$1")"
}
# A release list of the tags given, each as release_json makes it.
release_list() {
  local tag sep="" out="["
  for tag in "$@"; do
    out+="$sep$(release_json "$tag")"
    sep=","
  done
  printf '%s]' "$out"
}
stub_fetch() {
  local dir="$1" name
  mkdir -p "$dir/bin"
  printf '%s' "$2" >"$dir/proxy.body"
  printf '%s' "$3" >"$dir/github.body"
  for name in curl wget; do
    cat >"$dir/bin/$name" <<EOF
#!/usr/bin/env bash
printf '%s\n' "$name \$*" >>'$dir/fetches'
case "\$*" in
  *svm.saltbox.dev*) cat '$dir/proxy.body'; [[ ${4:-0} == 0 ]] || echo "$name: (${4:-0}) the proxy broke" >&2; exit ${4:-0} ;;
  *api.github.com*) cat '$dir/github.body'; [[ ${5:-0} == 0 ]] || echo "$name: (${5:-0}) GitHub broke" >&2; exit ${5:-0} ;;
  *) exit 22 ;;
esac
EOF
    chmod +x "$dir/bin/$name"
  done
}
# get_latest_version in the world `$1` with `$2` (curl or wget) and
# BETA_MODE `$3`: its status, then its stdout and stderr in the world.
latest_in() {
  local status=0
  (PATH="$1/bin:$PATH" DOWNLOAD_TOOL=$2 BETA_MODE=$3 get_latest_version) >"$1/stdout" 2>"$1/stderr" || status=$?
  echo "$status"
}
for tool in curl wget; do
  d=$(world "tag-proxy-$tool" 24.04)
  stub_fetch "$d" "$(release_json v1.2.3)" ''
  got=$(PATH="$d/bin:$PATH" DOWNLOAD_TOOL=$tool get_latest_version 2>"$d/stderr")
  [[ $got == "v1.2.3 $(digest_of stable-v1.2.3)" ]] || fail "tag-proxy-$tool: got '$got'"
  grep -q -- "https://svm.saltbox.dev/version?url=https://api.github.com/repos/saltyorg/sb-rust/releases/latest" \
    "$d/fetches" || fail "tag-proxy-$tool: $(cat "$d/fetches")"
  d=$(world "tag-github-$tool" 24.04)
  stub_fetch "$d" '' "$(printf '{ "tag_name": "v1.2.4", "assets": [ { "name": "sb_linux_amd64", "digest": "%s" } ] }' \
    "$(digest_of stable-v1.2.4)")"
  got=$(PATH="$d/bin:$PATH" DOWNLOAD_TOOL=$tool get_latest_version 2>"$d/stderr")
  [[ $got == "v1.2.4 $(digest_of stable-v1.2.4)" ]] || fail "tag-github-$tool: got '$got'"
  grep -Fq "SVM proxy unavailable" "$d/stderr" || fail "tag-github-$tool: $(cat "$d/stderr")"
  d=$(world "tag-invalid-$tool" 24.04)
  # shellcheck disable=SC2016 # a literal $(id): a tag that must never run
  stub_fetch "$d" '{"tag_name":"v1.2.3/../x"}' '{ "tag_name": "$(id)" }'
  status=0
  (PATH="$d/bin:$PATH" DOWNLOAD_TOOL=$tool get_latest_version) >"$d/stdout" 2>"$d/stderr" || status=$?
  [[ $status == 1 ]] || fail "tag-invalid-$tool: status $status, stdout $(cat "$d/stdout")"
  grep -Fq "Failed to fetch latest release version" "$d/stderr" || fail "tag-invalid-$tool: $(cat "$d/stderr")"
  # curl's https-only flags, on every fetch (wget's --https-only is
  # there too, though it covers the given URL only).
  if [[ $tool == curl ]]; then
    ! grep -v -- "--proto =https" "$d/fetches" | grep -q . || fail "tag-invalid-curl: $(cat "$d/fetches")"
  else
    ! grep -v -- "--https-only" "$d/fetches" | grep -q . || fail "tag-invalid-wget: $(cat "$d/fetches")"
  fi
done

# --beta: the highest version in the release list, prereleases included
# (rc.10 above rc.2, a release above its own rc, a tag that isn't a version
# dropped), from the list's URL, not latest's.
for tool in curl wget; do
  d=$(world "tag-beta-$tool" 24.04)
  stub_fetch "$d" "$(release_list 1.0.0 1.1.0-rc.2 nightly 1.1.0-rc.10 1.0.1)" ''
  got=$(PATH="$d/bin:$PATH" DOWNLOAD_TOOL=$tool BETA_MODE=true get_latest_version 2>"$d/stderr")
  [[ $got == "1.1.0-rc.10 $(digest_of beta-1.1.0-rc.10)" ]] || fail "tag-beta-$tool: got '$got'"
  grep -q -- "https://svm.saltbox.dev/version?url=https://api.github.com/repos/saltyorg/sb-rust/releases " "$d/fetches" \
    || grep -q -- "https://svm.saltbox.dev/version?url=https://api.github.com/repos/saltyorg/sb-rust/releases$" "$d/fetches" \
    || fail "tag-beta-$tool: $(cat "$d/fetches")"
  d=$(world "tag-beta-stable-$tool" 24.04)
  stub_fetch "$d" "$(release_list 1.0.0 1.0.0-rc.2)" ''
  got=$(PATH="$d/bin:$PATH" DOWNLOAD_TOOL=$tool BETA_MODE=true get_latest_version 2>"$d/stderr")
  [[ $got == "1.0.0 $(digest_of beta-1.0.0)" ]] || fail "tag-beta-stable-$tool: got '$got'"
done

# A failed transfer counts as no answer, even when part of the body
# arrived first: each body is read whole and parsed only when its fetch
# succeeded, so the partial one is dropped and GitHub is asked, and the
# lookup fails when GitHub's transfer fails too. A healthy proxy is the
# only fetch; an empty answer from both fails; a large answer whose
# picker stops reading early still counts. Each case with curl's and
# wget's own status for a broken transfer.
for tool in curl wget; do
  broke=18
  [[ $tool == curl ]] || broke=4
  # Beta: a cut-off list holds the older 1.0.0 only; GitHub's whole list
  # has 1.1.0-rc.3.
  d=$(world "tag-partial-beta-$tool" 24.04)
  stub_fetch "$d" '[{"tag_name":"1.0.0"},' "$(release_list 1.0.0 1.1.0-rc.3)" "$broke"
  [[ $(latest_in "$d" "$tool" true) == 0 ]] || fail "tag-partial-beta-$tool: $(cat "$d/stderr")"
  [[ $(cat "$d/stdout") == "1.1.0-rc.3 $(digest_of beta-1.1.0-rc.3)" ]] || fail "tag-partial-beta-$tool: got '$(cat "$d/stdout")'"
  grep -Fq "SVM proxy unavailable" "$d/stderr" || fail "tag-partial-beta-$tool: $(cat "$d/stderr")"
  # Stable: the tag of a body cut after its tag_name isn't taken either.
  d=$(world "tag-partial-stable-$tool" 24.04)
  stub_fetch "$d" '{"tag_name":"v1.0.0","na' "$(release_json v1.0.1)" "$broke"
  [[ $(latest_in "$d" "$tool" false) == 0 ]] || fail "tag-partial-stable-$tool: $(cat "$d/stderr")"
  [[ $(cat "$d/stdout") == "v1.0.1 $(digest_of stable-v1.0.1)" ]] || fail "tag-partial-stable-$tool: got '$(cat "$d/stdout")'"
  # Stable: a JSON array from the proxy for /releases/latest (first item
  # missing digest, second item having one) is rejected so GitHub is asked.
  d=$(world "tag-array-stable-$tool" 24.04)
  stub_fetch "$d" "[{\"tag_name\":\"v1.0.0\",\"assets\":[]},$(release_json v1.0.0)]" "$(release_json v1.0.2)"
  [[ $(latest_in "$d" "$tool" false) == 0 ]] || fail "tag-array-stable-$tool: $(cat "$d/stderr")"
  [[ $(cat "$d/stdout") == "v1.0.2 $(digest_of stable-v1.0.2)" ]] || fail "tag-array-stable-$tool: got '$(cat "$d/stdout")'"
  grep -Fq "SVM proxy unavailable" "$d/stderr" || fail "tag-array-stable-$tool: $(cat "$d/stderr")"
  # Both cut off after a tag: no tag, exit 1.
  d=$(world "tag-partial-both-$tool" 24.04)
  stub_fetch "$d" '[{"tag_name":"1.0.0"},' '[{"tag_name":"1.0.0"},{"tag_name":"1.1.0-rc.3"},' "$broke" "$broke"
  [[ $(latest_in "$d" "$tool" true) == 1 ]] || fail "tag-partial-both-$tool: stdout '$(cat "$d/stdout")'"
  [[ ! -s $d/stdout ]] || fail "tag-partial-both-$tool: stdout '$(cat "$d/stdout")'"
  grep -Fq "Failed to fetch latest release version from both" "$d/stderr" || fail "tag-partial-both-$tool: $(cat "$d/stderr")"
  # Both failing with no body (an HTTP error under curl -f): exit 1.
  d=$(world "tag-fail-both-$tool" 24.04)
  stub_fetch "$d" '' '' 22 22
  [[ $(latest_in "$d" "$tool" false) == 1 ]] || fail "tag-fail-both-$tool: stdout '$(cat "$d/stdout")'"
  [[ $(wc -l <"$d/fetches") == 2 ]] || fail "tag-fail-both-$tool: $(cat "$d/fetches")"
  # Each tool's own error is in the failure, -v or not.
  grep -Fq "SVM proxy: $tool: (22) the proxy broke" "$d/stderr" || fail "tag-fail-both-$tool: $(cat "$d/stderr")"
  grep -Fq "GitHub API: $tool: (22) GitHub broke" "$d/stderr" || fail "tag-fail-both-$tool: $(cat "$d/stderr")"
  # A tool that fails without a word: its exit status.
  d=$(world "tag-fail-silent-$tool" 24.04)
  mkdir "$d/bin"
  printf '#!/bin/sh\nexit 4\n' >"$d/bin/$tool"
  chmod +x "$d/bin/$tool"
  [[ $(latest_in "$d" "$tool" false) == 1 ]] || fail "tag-fail-silent-$tool: stdout '$(cat "$d/stdout")'"
  grep -Fq "GitHub API: $tool exited with status 4" "$d/stderr" || fail "tag-fail-silent-$tool: $(cat "$d/stderr")"
  # A proxy that fails while GitHub answers: its error goes to the run
  # log, not stderr.
  d=$(world "tag-proxy-error-$tool" 24.04)
  stub_fetch "$d" '' "$(release_json v1.0.3)" 22
  [[ $(LOG_STAGE="$d/run.log" latest_in "$d" "$tool" false) == 0 ]] || fail "tag-proxy-error-$tool: $(cat "$d/stderr")"
  ! grep -Fq "the proxy broke" "$d/stderr" || fail "tag-proxy-error-$tool: $(cat "$d/stderr")"
  grep -Fq "SVM proxy: $tool: (22) the proxy broke" "$d/run.log" || fail "tag-proxy-error-$tool log: $(tr '\0' '\n' <"$d/run.log")"
  # Both answering with an empty body: exit 1.
  d=$(world "tag-empty-both-$tool" 24.04)
  stub_fetch "$d" '' ''
  [[ $(latest_in "$d" "$tool" true) == 1 ]] || fail "tag-empty-both-$tool: stdout '$(cat "$d/stdout")'"
  # A healthy proxy: its tag, GitHub never asked, no warning.
  d=$(world "tag-healthy-$tool" 24.04)
  stub_fetch "$d" "$(release_list 1.0.0 1.1.0-rc.3)" "$(release_list 9.0.0)"
  [[ $(latest_in "$d" "$tool" true) == 0 ]] || fail "tag-healthy-$tool: $(cat "$d/stderr")"
  [[ $(cat "$d/stdout") == "1.1.0-rc.3 $(digest_of beta-1.1.0-rc.3)" ]] || fail "tag-healthy-$tool: got '$(cat "$d/stdout")'"
  [[ $(wc -l <"$d/fetches") == 1 ]] || fail "tag-healthy-$tool: $(cat "$d/fetches")"
  [[ ! -s $d/stderr ]] || fail "tag-healthy-$tool: $(cat "$d/stderr")"
  # A large stable answer from the proxy (about 3 MB, with many tag_name
  # fields nested in its assets): read whole, the release's own tag and
  # its asset's digest taken, GitHub not asked.
  d=$(world "tag-large-$tool" 24.04)
  stub_fetch "$d" '' "$(release_json v9.0.0)"
  awk -v digest="$(digest_of stable-v1.2.5)" 'BEGIN {
    print "{\"tag_name\":\"v1.2.5\",\"assets\":["
    for (i = 0; i < 150000; i++) print "{\"tag_name\":\"v0.0.1\"},"
    print "{\"name\":\"sb_linux_amd64\",\"digest\":\"" digest "\"}]}"
  }' >"$d/proxy.body"
  [[ $(latest_in "$d" "$tool" false) == 0 ]] || fail "tag-large-$tool: $(cat "$d/stderr")"
  [[ $(cat "$d/stdout") == "v1.2.5 $(digest_of stable-v1.2.5)" ]] || fail "tag-large-$tool: got '$(cat "$d/stdout")'"
  [[ $(wc -l <"$d/fetches") == 1 ]] || fail "tag-large-$tool: $(cat "$d/fetches")"
done
# The release JSON is parsed, never matched as text: a tag or a digest
# nested in another field is never taken, the asset's digest is the one
# of the channel's asset, and a tag that would split into more than one
# line is refused.
d=$(world tag-nested 24.04)
stub_fetch "$d" "{\"author\":{\"tag_name\":\"v9.9.9\",\"digest\":\"$(digest_of nested)\"},$(release_json v1.2.3 | cut -c2-)" ''
[[ $(latest_in "$d" curl false) == 0 ]] || fail "tag-nested: $(cat "$d/stderr")"
[[ $(cat "$d/stdout") == "v1.2.3 $(digest_of stable-v1.2.3)" ]] || fail "tag-nested: got '$(cat "$d/stdout")'"
[[ $(latest_in "$d" curl true) == 0 ]] || fail "tag-nested beta: $(cat "$d/stderr")"
[[ $(cat "$d/stdout") == "v1.2.3 $(digest_of beta-v1.2.3)" ]] || fail "tag-nested beta: got '$(cat "$d/stdout")'"
d=$(world tag-split 24.04)
stub_fetch "$d" "{\"tag_name\":\"v1.0.0\\nv9.9.9 $(digest_of split)\",\"assets\":[]}" ''
[[ $(latest_in "$d" curl false) == 1 ]] || fail "tag-split: stdout '$(cat "$d/stdout")'"
grep -Fq "Failed to fetch latest release version" "$d/stderr" || fail "tag-split: $(cat "$d/stderr")"
# A release whose asset has no usable digest (none, null, not a SHA-256,
# only the other channel's asset) is refused before any download.
for case in none null short other; do
  d=$(world "digest-$case" 24.04)
  case $case in
    none) asset='{"name":"sb_linux_amd64"}' ;;
    null) asset='{"name":"sb_linux_amd64","digest":null}' ;;
    short) asset='{"name":"sb_linux_amd64","digest":"sha256:abc"}' ;;
    other) asset="{\"name\":\"sb_linux_amd64_beta\",\"digest\":\"$(digest_of beta)\"}" ;;
  esac
  stub_fetch "$d" "{\"tag_name\":\"v1.2.3\",\"assets\":[$asset]}" ''
  [[ $(latest_in "$d" curl false) == 1 ]] || fail "digest-$case: stdout '$(cat "$d/stdout")'"
  [[ ! -s $d/stdout ]] || fail "digest-$case: stdout '$(cat "$d/stdout")'"
  grep -Fq "Release v1.2.3 has no SHA-256 digest for sb_linux_amd64" "$d/stderr" || fail "digest-$case: $(cat "$d/stderr")"
  [[ $(wc -l <"$d/fetches") == 2 ]] || fail "digest-$case: GitHub not asked: $(cat "$d/fetches")"
done
# A proxy answer without a digest, and GitHub failing: the refusal names
# GitHub's error too.
d=$(world digest-github-fails 24.04)
stub_fetch "$d" '{"tag_name":"v1.2.3","assets":[]}' '' 0 22
[[ $(latest_in "$d" curl false) == 1 ]] || fail "digest-github-fails: stdout '$(cat "$d/stdout")'"
grep -Fq "has no SHA-256 digest" "$d/stderr" || fail "digest-github-fails: $(cat "$d/stderr")"
grep -Fq "GitHub API: curl: (22) GitHub broke" "$d/stderr" || fail "digest-github-fails: $(cat "$d/stderr")"
# A proxy answer without a usable digest is not taken: GitHub is asked,
# as for an empty answer, and its release is used.
d=$(world digest-fallback 24.04)
stub_fetch "$d" '{"tag_name":"v1.2.3","assets":[{"name":"sb_linux_amd64"}]}' "$(release_json v1.2.3)"
[[ $(latest_in "$d" curl false) == 0 ]] || fail "digest-fallback: $(cat "$d/stderr")"
[[ $(cat "$d/stdout") == "v1.2.3 $(digest_of stable-v1.2.3)" ]] || fail "digest-fallback: got '$(cat "$d/stdout")'"
grep -Fq "SVM proxy's answer has no SHA-256 digest, falling back to GitHub API" "$d/stderr" \
  || fail "digest-fallback: $(cat "$d/stderr")"

# The dependencies: python3 (the release JSON and ELF header) and
# sha256sum (the download's digest) are required with the rest; `file`
# is not required (minimal Ubuntu cloud images omit it). A host without
# a required command is refused, naming each missing command. PATH holds
# only what the case gives it (bash's builtins need none).
d=$(world deps 24.04)
mkdir -p "$d/bin"
for cmd in curl mktemp install python3 sha256sum; do
  ln -s "$(command -v "$cmd" || command -v true)" "$d/bin/$cmd"
done
(PATH="$d/bin" check_dependencies) >/dev/null 2>"$d/stderr" || fail "deps all: $(cat "$d/stderr")"
for missing in "python3" "sha256sum" "python3 sha256sum"; do
  for cmd in python3 sha256sum; do
    ln -sf "$(command -v "$cmd")" "$d/bin/$cmd"
  done
  for cmd in $missing; do
    rm -f "$d/bin/$cmd"
  done
  status=0
  (PATH="$d/bin" check_dependencies) >/dev/null 2>"$d/stderr" || status=$?
  [[ $status == 1 ]] || fail "deps without $missing: status $status"
  grep -Fq "Missing required dependencies: $missing" "$d/stderr" || fail "deps without $missing: $(cat "$d/stderr")"
done
d=$(world beta-option 24.04)
(
  parse_args --beta -v
  [[ ${BETA_MODE} == true ]] || fail "--beta not read"
  [[ ${VERBOSE_GIVEN} == true ]] || fail "-v not recorded"
)
grep -Fq -- "--beta" <(usage) || fail "usage has no --beta"
! grep -Fq -- "--verbose" <(usage) || fail "usage still lists --verbose"

# The architecture: x86_64 (and its Debian name) only; arm64 binaries
# are published for later, but no script installs them until Saltbox
# supports arm64 (the maintainer, 2026-11-18), so aarch64 is refused with
# the installer's message, as anything else is.
for arch in x86_64 amd64; do
  d=$(world "arch-$arch" 24.04)
  mkdir -p "$d/bin"
  # shellcheck disable=SC2016 # the stand-in's own $1
  printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo %s ;; esac\n' "$arch" >"$d/bin/uname"
  chmod +x "$d/bin/uname"
  (PATH="$d/bin:$PATH" detect_platform) >/dev/null 2>"$d/stderr" || fail "arch $arch: $(cat "$d/stderr")"
done
for arch in aarch64 arm64 mips; do
  # shellcheck disable=SC2016 # the stand-in's own $1
  printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo %s ;; esac\n' "$arch" >"$d/bin/uname"
  status=0
  (PATH="$d/bin:$PATH" detect_platform) >/dev/null 2>"$d/stderr" || status=$?
  if [[ $status != 1 ]] || ! grep -Fq "Unsupported architecture: $arch" "$d/stderr" \
    || ! grep -Fq "This installer only supports x86_64/amd64" "$d/stderr"; then
    fail "arch $arch: status $status, $(cat "$d/stderr")"
  fi
done
[[ $(BETA_MODE=false asset_name) == sb_linux_amd64 ]] || fail "asset amd64"
[[ $(BETA_MODE=true asset_name) == sb_linux_amd64_beta ]] || fail "asset amd64 beta"

# The download: GitHub's releases path for the tag and the asset only,
# https only, into the temporary directory; a failing tool is retried,
# then refused.
for tool in curl wget; do
  d=$(world "download-$tool" 24.04)
  mkdir -p "$d/bin" "$d/tmp"
  cat >"$d/bin/$tool" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >>'$d/fetches'
exit 22
EOF
  chmod +x "$d/bin/$tool"
  status=0
  (
    # shellcheck disable=SC2030 # PATH local to the subshell, on purpose
    PATH="$d/bin:$PATH"
    DOWNLOAD_TOOL=$tool
    TEMP_DIR="$d/tmp"
    RETRY_DELAY=0
    download_binary v1.2.3
  ) >"$d/stdout" 2>"$d/stderr" || status=$?
  [[ $status == 1 ]] || fail "download-$tool: status $status"
  [[ $(wc -l <"$d/fetches") == 3 ]] || fail "download-$tool: tries $(cat "$d/fetches")"
  grep -Fq -- "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64" "$d/fetches" \
    || fail "download-$tool: $(cat "$d/fetches")"
  grep -Fq -- "$d/tmp/sb" "$d/fetches" || fail "download-$tool: not into the temp dir"
  : >"$d/fetches"
  (
    # shellcheck disable=SC2030,SC2031 # this subshell's own PATH, as the one above
    export PATH="$d/bin:$PATH"
    DOWNLOAD_TOOL=$tool TEMP_DIR="$d/tmp" RETRY_DELAY=0 BETA_MODE=true download_binary 1.1.0-rc.1
  ) >/dev/null 2>&1 || true
  grep -Fq -- "https://github.com/saltyorg/sb-rust/releases/download/1.1.0-rc.1/sb_linux_amd64_beta" "$d/fetches" \
    || fail "download-beta-$tool: $(cat "$d/fetches")"
  grep -Fq "Failed to download binary after 3 attempts" "$d/stderr" || fail "download-$tool: $(cat "$d/stderr")"
done

# The downloaded file: too small, not an ELF executable, or failing to
# run is refused; nothing is installed.
d=$(world verify 24.04)
TEMP_DIR="$d"
printf 'tiny' >"$d/small"
status=0
(verify_binary "$d/small" v1.2.3) >/dev/null 2>"$d/stderr" || status=$?
if [[ $status != 1 ]] || ! grep -Fq "is too small" "$d/stderr"; then
  fail "verify small: $(cat "$d/stderr")"
fi
head -c 2000000 /dev/zero >"$d/zeros"
zeros_digest="sha256:$(sha256sum <"$d/zeros" | cut -d' ' -f1)"
status=0
(verify_binary "$d/zeros" v1.2.3 "$zeros_digest") >/dev/null 2>"$d/stderr" || status=$?
if [[ $status != 1 ]] || ! grep -Fq "not a valid Linux executable" "$d/stderr"; then
  fail "verify zeros: $(cat "$d/stderr")"
fi
# Invented ELF headers (padded to 2 MB when passed through verify_binary)
# covering wrong machine (aarch64), 32-bit, big-endian, non-executable
# type (ET_REL), and valid ET_EXEC / ET_DYN x86-64 headers.
make_elf() { # path class data version type machine total_size
  python3 -I -c '
import struct
import sys

path = sys.argv[1]
cls, data, ver, etype, emachine, size = (int(x) for x in sys.argv[2:8])
hdr = bytearray(64)
hdr[0:4] = b"\x7fELF"
hdr[4] = cls
hdr[5] = data
hdr[6] = ver
endian = "<" if data == 1 else ">"
struct.pack_into(endian + "HH", hdr, 16, etype, emachine)
with open(path, "wb") as f:
    f.write(hdr[:size])
    if size > len(hdr):
        f.write(b"\x00" * (size - len(hdr)))
' "$@"
}
for elf_case in \
  "aarch64 2 1 1 3 183 unsupported machine (183, expected x86-64)" \
  "elf32 1 1 1 3 3 unsupported ELF header" \
  "bigendian 2 2 1 3 62 unsupported ELF header" \
  "bad-version 2 1 2 3 62 unsupported ELF header" \
  "et-rel 2 1 1 1 62 unsupported type (1)" \
  "et-core 2 1 1 4 62 unsupported type (4)"; do
  read -r elf_name cls data ver etype emachine want_msg <<<"$elf_case"
  make_elf "$d/$elf_name" "$cls" "$data" "$ver" "$etype" "$emachine" 2000000
  elf_digest="sha256:$(sha256sum <"$d/$elf_name" | cut -d' ' -f1)"
  status=0
  (verify_binary "$d/$elf_name" v1.2.3 "$elf_digest") >/dev/null 2>"$d/stderr" || status=$?
  if [[ $status != 1 ]] || ! grep -Fq "not a valid Linux executable" "$d/stderr" \
    || ! grep -Fq "$want_msg" "$d/stderr"; then
    fail "verify $elf_name: status $status; $(cat "$d/stderr")"
  fi
done
# Direct check_elf_x86_64 cases: ET_EXEC and ET_DYN pass, short header fails.
make_elf "$d/et-exec" 2 1 1 2 62 64
[[ $(check_elf_x86_64 "$d/et-exec") == "ELF 64-bit LSB executable, x86-64" ]] \
  || fail "check_elf_x86_64 ET_EXEC failed"
make_elf "$d/et-dyn" 2 1 1 3 62 64
[[ $(check_elf_x86_64 "$d/et-dyn") == "ELF 64-bit LSB pie executable, x86-64" ]] \
  || fail "check_elf_x86_64 ET_DYN failed"
make_elf "$d/et-short" 2 1 1 3 62 32
status=0
out=$(check_elf_x86_64 "$d/et-short") || status=$?
[[ $status == 1 && $out == "not an ELF file" ]] \
  || fail "check_elf_x86_64 short: status $status, out '$out'"
# An ELF executable that isn't sb: bash, run as `bash version`, fails.
cp "$(command -v bash)" "$d/bash"
bash_digest="sha256:$(sha256sum <"$d/bash" | cut -d' ' -f1)"
status=0
(verify_binary "$d/bash" v1.2.3 "$bash_digest") >/dev/null 2>"$d/stderr" || status=$?
[[ $status == 1 ]] || fail "verify bash: status $status; $(cat "$d/stderr")"
grep -Fq "Binary failed to execute" "$d/stderr" || fail "verify bash: $(cat "$d/stderr")"

# The download's SHA-256 against the release asset's digest, before
# anything parses it (`python3`, a stand-in here that records its call)
# or it is made executable or run: another digest, or none, is refused,
# the file left as downloaded (0644 here), never typed and never run.
cp "$d/bash" "$d/unverified"
chmod 0644 "$d/unverified"
mkdir -p "$d/recpy"
printf '#!/bin/sh
echo called >>"%s"
echo "ELF 64-bit LSB pie executable, x86-64"
' "$d/elf-called" >"$d/recpy/python3"
chmod +x "$d/recpy/python3"
for digest in "$(digest_of other)" "" "-"; do
  status=0
  rm -f "$d/elf-called" "$d/run.log"
  # shellcheck disable=SC2031 # PATH local to this subshell, on purpose
  (PATH="$d/recpy:$PATH" LOG_STAGE="$d/run.log" verify_binary "$d/unverified" v1.2.3 "$digest") >/dev/null 2>"$d/stderr" || status=$?
  [[ ! -e $d/elf-called ]] || fail "verify digest '$digest': ELF parser ran before the digest check"
  [[ $status == 1 ]] || fail "verify digest '$digest': status $status; $(cat "$d/stderr")"
  if [[ -n $digest && $digest != - ]]; then
    grep -Fq "SHA-256 mismatch!" "$d/stderr" || fail "verify digest '$digest': $(cat "$d/stderr")"
    grep -Fq "$digest" "$d/stderr" || fail "verify digest '$digest': expected digest not named"
    grep -Fq "$bash_digest" "$d/stderr" || fail "verify digest '$digest': downloaded digest not named"
  else
    grep -Fq "No SHA-256 digest to check the download against" "$d/stderr" || fail "verify digest '$digest': $(cat "$d/stderr")"
  fi
  [[ $(stat -c %a "$d/unverified") == 644 ]] || fail "verify digest '$digest': made executable"
  ! grep -Fq "Testing binary execution" "$d/run.log" 2>/dev/null || fail "verify digest '$digest': run"
done

# The version line: the same copy of bash run as `bash version` in a
# directory holding a `version` script, which bash runs, so the ELF says
# what each case needs. A warning on stderr (sb's about a bad theme
# config) doesn't spoil the line; another version or another line is
# refused.
version_case() {
  local name="$1" stdout="$2" tag="$3" channel="${4:-Release channel: release}" beta="${5:-false}"
  local dir="$root/version-$name"
  mkdir -p "$dir"
  printf '#!/bin/sh\nprintf "%%s\\n%%s\\n" "%s" "%s"\necho "warning: theme config is broken" >&2\n' "$stdout" "$channel" \
    >"$dir/version"
  status=0
  (cd "$dir" && TEMP_DIR="$dir" BETA_MODE="$beta" verify_binary "$d/bash" "$tag" "$bash_digest") \
    >"$dir/out" 2>"$dir/err" || status=$?
  echo "$status"
}
[[ $(version_case good "Saltbox CLI version: 1.2.3 (commit: abc1234)" v1.2.3) == 0 ]] \
  || fail "verify good: $(cat "$root/version-good/err")"
[[ $(version_case bare-tag "Saltbox CLI version: 1.2.3 (commit: abc1234)" 1.2.3) == 0 ]] \
  || fail "verify bare tag: $(cat "$root/version-bare-tag/err")"
[[ $(version_case mismatch "Saltbox CLI version: 1.2.2 (commit: abc1234)" v1.2.3) == 1 ]] \
  || fail "verify mismatch passed"
grep -Fq "Version mismatch!" "$root/version-mismatch/err" || fail "verify mismatch: $(cat "$root/version-mismatch/err")"
[[ $(version_case format "sb 1.2.3" v1.2.3) == 1 ]] || fail "verify format passed"
grep -Fq "Version output format is incorrect!" "$root/version-format/err" \
  || fail "verify format: $(cat "$root/version-format/err")"
grep -Fq "warning: theme config is broken" "$root/version-format/err" \
  || fail "verify format: stderr not shown"
[[ $(version_case no-commit "Saltbox CLI version: 1.2.3 (commit: )" v1.2.3) == 1 ]] \
  || fail "verify a raw build passed"
# The channel: release by default, beta with --beta; another is refused.
[[ $(version_case beta "Saltbox CLI version: 1.2.3 (commit: abc1234)" 1.2.3 "Release channel: beta" true) == 0 ]] \
  || fail "verify beta: $(cat "$root/version-beta/err")"
[[ $(version_case wrong-channel "Saltbox CLI version: 1.2.3 (commit: abc1234)" 1.2.3 "Release channel: beta") == 1 ]] \
  || fail "verify a beta binary as release passed"
grep -Fq "Channel mismatch!" "$root/version-wrong-channel/err" || fail "verify channel: $(cat "$root/version-wrong-channel/err")"
[[ $(version_case none-channel "Saltbox CLI version: 1.2.3 (commit: abc1234)" 1.2.3 "Release channel: none (self-update disabled)") == 1 ]] \
  || fail "verify a none binary passed"

# --repair never installs an older release than the installed sb says
# it is (a proxy answering with an older genuine release can't roll a host
# back), except a prerelease going to the release channel, as `sb
# self-update --channel release` does. The same version, a newer one, an
# installed sb that doesn't run or say its version, sb-go's 0.1 line, and
# no installed sb at all are installed. A stand-in installed sb prints
# the case's `version` lines.
downgrade_case() {
  local name="$1" installed="$2" new="$3" beta="${4:-false}"
  local dir="$root/downgrade-$name"
  mkdir -p "$dir"
  if [[ $installed == missing ]]; then
    :
  elif [[ $installed == broken ]]; then
    printf '#!/bin/sh
exit 1
' >"$dir/sb"
  else
    printf '#!/bin/sh
printf "%%s\n%%s\n" "Saltbox CLI version: %s (commit: abc1234)" "Release channel: x"
' \
      "$installed" >"$dir/sb"
  fi
  [[ ! -e $dir/sb ]] || chmod +x "$dir/sb"
  status=0
  (INSTALL_PATH="$dir/sb" BETA_MODE="$beta" refuse_older_than_installed "$new") \
    >"$dir/out" 2>"$dir/err" || status=$?
  echo "$status"
}
for case in "older 1.2.0 v1.1.0 false 1" "older-rc 1.2.0-rc.2 1.2.0-rc.1 true 1" \
  "rc-below-release 1.2.0 1.2.0-rc.3 true 1" "same 1.2.0 v1.2.0 false 0" "newer 1.1.0 1.2.0 false 0" \
  "release-over-rc 1.2.0-rc.1 v1.2.0 false 0" "rc-to-release 1.3.0-rc.1 v1.2.0 false 0" \
  "rc-to-release-beta 1.3.0-rc.1 1.2.0 true 1" "sb-go 0.1.6 v1.0.0 false 0" \
  "broken broken v1.0.0 false 0" "missing missing v1.0.0 false 0" "unparsed sb-9.9.9 v1.0.0 false 0"; do
  read -r name installed new beta want <<<"$case"
  got=$(downgrade_case "$name" "$installed" "$new" "$beta")
  [[ $got == "$want" ]] || fail "downgrade $name: status $got, want $want; $(cat "$root/downgrade-$name/err")"
  if [[ $want == 1 ]]; then
    grep -Fq "Release ${new#v} is older than the installed sb ${installed}" "$root/downgrade-$name/err" \
      || fail "downgrade $name: $(cat "$root/downgrade-$name/err")"
  fi
done
grep -Fq "over the prerelease 1.3.0-rc.1" "$root/downgrade-rc-to-release/err" \
  || fail "downgrade rc-to-release: $(cat "$root/downgrade-rc-to-release/err")"
# Through main: --repair refuses before any download, the binary as it
# was; a fresh install isn't compared.
for mode in repair fresh; do
  d=$(world "downgrade-main-$mode" 24.04)
  printf '#!/bin/sh
echo "Saltbox CLI version: 10.0.0 (commit: abc1234)"
' >"$d/installed-sb"
  chmod +x "$d/installed-sb"
  if [[ $mode == repair ]]; then
    run_main "$d" --repair
    status_is "$d" 1
    has_line get_latest_version "$d/trace" || fail "downgrade-main-repair: no lookup"
    ! has_line download_binary "$d/trace" || fail "downgrade-main-repair: downloaded"
    has_line original-binary "$d/installed-binary" || fail "downgrade-main-repair: changed the binary"
    grep -Fq "Release 9.9.9 is older than the installed sb 10.0.0" "$d/stderr" \
      || fail "downgrade-main-repair: $(cat "$d/stderr")"
  else
    run_main "$d"
    status_is "$d" 0
    ran_through "$d" yes
  fi
done

# install_binary: staged under a name mktemp makes beside the installed
# binary, never the predictable `.install.<pid>` (a directory planted
# there is left alone), then moved into place, root's and 0755, nothing
# staged left; a failed move leaves nothing staged either (cleanup). A
# stand-in mv records the staged name and moves, or fails when asked.
d=$(world install 24.04)
mkdir -p "$d/bin" "$d/usr-local-bin" "$d/usr-local-bin/sb.install.$$"
printf 'new-binary\n' >"$d/new"
real_mv=$(command -v mv)
cat >"$d/bin/mv" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$3" >'$d/staged-name'
[ ! -e '$d/mv-fails' ] || exit 1
exec '$real_mv' "\$@"
EOF
chmod +x "$d/bin/mv"
status=0
(
  # shellcheck disable=SC2030,SC2031 # this subshell's own PATH, on purpose
  PATH="$d/bin:$PATH"
  INSTALL_PATH="$d/usr-local-bin/sb"
  trap cleanup EXIT
  install_binary "$d/new"
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 0 ]] || fail "install: status $status; $(cat "$d/stderr")"
cmp -s "$d/new" "$d/usr-local-bin/sb" || fail "install: the installed file isn't the binary"
[[ $(stat -c '%U:%G %a' "$d/usr-local-bin/sb") == "root:root 755" ]] \
  || fail "install: $(stat -c '%U:%G %a' "$d/usr-local-bin/sb")"
staged=$(cat "$d/staged-name")
[[ $staged =~ ^$d/usr-local-bin/sb\.install\.[A-Za-z0-9]{6}$ && $staged != "$d/usr-local-bin/sb.install.$$" ]] \
  || fail "install: staged as $staged"
[[ -d $d/usr-local-bin/sb.install.$$ ]] || fail "install: the planted directory was touched"
[[ $(find "$d/usr-local-bin" -name 'sb.install.*' ! -name "sb.install.$$" | wc -l) == 0 ]] \
  || fail "install: staged files left: $(ls "$d/usr-local-bin")"
touch "$d/mv-fails"
status=0
(
  # shellcheck disable=SC2030,SC2031 # this subshell's own PATH, on purpose
  PATH="$d/bin:$PATH"
  INSTALL_PATH="$d/usr-local-bin/sb"
  trap cleanup EXIT
  install_binary "$d/new"
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 1 ]] || fail "install with a failing move: status $status"
grep -Fq "Failed to move binary into place" "$d/stderr" || fail "install with a failing move: $(cat "$d/stderr")"
[[ $(find "$d/usr-local-bin" -name 'sb.install.*' ! -name "sb.install.$$" | wc -l) == 0 ]] \
  || fail "install with a failing move: staged files left: $(ls "$d/usr-local-bin")"

# A download cut short under `curl ... | bash`: the brace group around the
# script makes every cut a syntax error, never a run that exits 0 with
# nothing done (so `&& cd /srv/git/saltbox` can't follow it). Any cut
# after the opening brace on line 2 (one inside the shebang line leaves
# bash a comment).
size=$(stat -c%s "$script")
for cut in 23 200 2000 $((size / 2)) $((size - 3)); do
  status=0
  head -c "$cut" "$script" | bash >/dev/null 2>&1 || status=$?
  [[ $status != 0 ]] || fail "a script cut at $cut of $size bytes exited 0"
done

# Run log: details go to `${LOG_DIR}/sb.log` (0700 directory, matching
# sb's RunLog::open), never stderr; failures print `details: <file> (run <id>)`
# except when `sb setup` failed (which prints its own); `-v` prints a
# one-line notice pointing at the log; multi-line/control-char messages
# stay one line; unsafe paths/links/dirs are refused with a warning.
d=$(world log-ok 24.04)
(
  LOG_DIR="$d/logs"
  TEMP_DIR="$d/tmp"
  mkdir -p "$TEMP_DIR"
  trap cleanup EXIT
  log_detail "early detail line"
  init_log
  log_detail "later detail line"
  log_info "visible info line"
) >"$d/stdout" 2>"$d/stderr"
[[ $(stat -c %a "$d/logs") == 700 ]] || fail "log-ok: dir mode $(stat -c %a "$d/logs")"
grep -Fq "visible info line" "$d/stderr" || fail "log-ok: missing info on stderr"
! grep -Fq "early detail line" "$d/stderr" || fail "log-ok: detail leaked to stderr"
! grep -Fq "later detail line" "$d/stderr" || fail "log-ok: detail leaked to stderr"
! grep -Fq "details:" "$d/stderr" || fail "log-ok: details pointer shown on success"
grep -Fq 'run started command="install.sh"' "$d/logs/sb.log" || fail "log-ok: no run started"
grep -Fq "DEBUG run{run=" "$d/logs/sb.log" || fail "log-ok: no DEBUG level"
grep -Fq "early detail line" "$d/logs/sb.log" || fail "log-ok: missing early detail"
grep -Fq "later detail line" "$d/logs/sb.log" || fail "log-ok: missing later detail"
grep -Fq 'run finished outcome="done"' "$d/logs/sb.log" || fail "log-ok: no run finished"

d=$(world log-fail 24.04)
status=0
(
  LOG_DIR="$d/logs"
  TEMP_DIR="$d/tmp"
  mkdir -p "$TEMP_DIR"
  trap cleanup EXIT
  init_log
  log_detail $'secret-free detail\nforged line\r\x1b[31mred'
  log_error "download failed"
  exit 1
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 1 ]] || fail "log-fail: status $status"
pointer_line=$(grep -F "details: $d/logs/sb.log (run " "$d/stderr" || true)
[[ -n $pointer_line ]] || fail "log-fail: no details pointer: $(cat "$d/stderr")"
run_id=$(sed -n 's|^details: .* (run \([0-9a-f]\{16\}\))$|\1|p' <<<"$pointer_line")
[[ -n $run_id ]] || fail "log-fail: bad run id in '$pointer_line'"
grep -Fq "run{run=$run_id}: install: run finished outcome=\"failed (exit 1)\"" "$d/logs/sb.log" \
  || fail "log-fail: missing run finished for $run_id: $(cat "$d/logs/sb.log")"
grep -Fq 'secret-free detail\nforged line\r\x1b[31mred' "$d/logs/sb.log" \
  || fail "log-fail: control chars not escaped: $(cat "$d/logs/sb.log")"
! grep -Fqx "forged line" "$d/logs/sb.log" || fail "log-fail: newline split record"

d=$(world log-setup-fail 24.04)
status=0
(
  LOG_DIR="$d/logs"
  TEMP_DIR="$d/tmp"
  mkdir -p "$TEMP_DIR"
  trap cleanup EXIT
  init_log
  SETUP_FAILED=true
  exit 3
) >"$d/stdout" 2>"$d/stderr" || status=$?
[[ $status == 3 ]] || fail "log-setup-fail: status $status"
! grep -Fq "details:" "$d/stderr" || fail "log-setup-fail: duplicate details pointer: $(cat "$d/stderr")"
grep -Fq 'run finished outcome="failed (exit 3)"' "$d/logs/sb.log" \
  || fail "log-setup-fail: no run finished"

d=$(world log-verbose-flag 24.04)
(
  LOG_DIR="$d/logs"
  TEMP_DIR="$d/tmp"
  mkdir -p "$TEMP_DIR"
  trap cleanup EXIT
  parse_args -v
  init_log
) >"$d/stdout" 2>"$d/stderr"
grep -Fq -- "-v isn't needed: installer logs full detail to $d/logs/sb.log (run " "$d/stderr" \
  || fail "log-verbose-flag: $(cat "$d/stderr")"

# Unsafe log locations: refused with a warning, nothing clobbered or chmodded.
d=$(world log-unsafe 24.04)
mkdir -p "$d/tmp" "$d/mixed" "$d/symdir" "$d/harddir"
chmod 0755 "$d/mixed"
printf 'not-a-log\n' >"$d/mixed/other.txt"
printf 'keep\n' >"$d/outside"
ln -s "$d/outside" "$d/symdir/sb.log"
chmod 0700 "$d/symdir"
printf 'keep-hard\n' >"$d/hardtarget"
ln "$d/hardtarget" "$d/harddir/sb.log"
chmod 0700 "$d/harddir"
printf 'file-not-dir\n' >"$d/asfile"
for bad in "$d/../escape" "$d/mixed" "$d/symdir" "$d/harddir" "$d/asfile"; do
  (
    LOG_DIR="$bad"
    TEMP_DIR="$d/tmp"
    init_log
    [[ -z $LOG_POINTER ]] || fail "log-unsafe '$bad': opened log unexpectedly"
  ) >"$d/stdout" 2>"$d/stderr"
  grep -Fq "no run log this time" "$d/stderr" || fail "log-unsafe '$bad': no warning: $(cat "$d/stderr")"
done
[[ $(stat -c %a "$d/mixed") == 755 ]] || fail "log-unsafe mixed: mode changed to $(stat -c %a "$d/mixed")"
[[ $(cat "$d/outside") == keep ]] || fail "log-unsafe symlink: target modified"
[[ $(cat "$d/hardtarget") == keep-hard ]] || fail "log-unsafe hardlink: target modified"

echo "PASS: install.sh's release lists, root guard, options, setup call, tag, download and checks"
