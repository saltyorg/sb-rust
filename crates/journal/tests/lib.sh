# Shared by compare.sh, compat.sh, follow.sh, seeds.sh and stress.sh,
# sourced inside each container (as /lib.sh): apt-get installs with retries
# and loud failure, and the release's journald started standalone, waited
# for until it takes an entry, rather than for a fixed time.
# shellcheck shell=bash disable=SC2034 # jdpid is read by the scripts that source this

# apt_install PKG...: update the package lists and install PKG... with
# retries for transient Ubuntu mirror failures; on failure print apt-get's
# captured output to stderr and return 1 so callers stop loudly instead of
# continuing without the packages.
apt_install() {
  local log attempt step rc=0
  local opts=(-o Acquire::Retries=5 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30)
  log=$(mktemp) || return 1
  for attempt in 1 2 3; do
    rc=0
    step=update
    if apt-get "${opts[@]}" update -q >"$log" 2>&1; then
      step=install
      if apt-get "${opts[@]}" install -y -q -- "$@" >>"$log" 2>&1; then
        rm -f "$log"
        return 0
      else
        rc=$?
      fi
    else
      rc=$?
    fi
    if [ "$attempt" -lt 3 ]; then
      sleep $((attempt * 5))
    fi
  done
  echo "  FAIL  apt-get $step ($*) failed after 3 attempts (exit $rc):" >&2
  cat "$log" >&2
  rm -f "$log"
  return 1
}

# start_jd JOURNALD TAG: JOURNALD in the background (its pid in jdpid),
# returning once its stream socket takes a probe line, logged under TAG
# (systemd-cat, which fails until journald listens), within 5 s; else
# the caller's `bad`.
start_jd() {
  "$1" >/dev/null 2>&1 &
  jdpid=$!
  for _ in $(seq 1 50); do
    [ -S /run/systemd/journal/stdout ] && echo probe | systemd-cat -t "$2" 2>/dev/null && return 0
    sleep 0.1
  done
  bad "journald did not start"
}
