# Shared by compare.sh, compat.sh, follow.sh and stress.sh, sourced inside
# each container (as /lib.sh): the release's journald started standalone,
# waited for until it takes an entry, rather than for a fixed time.
# shellcheck shell=bash disable=SC2034 # jdpid is read by the scripts that source this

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
