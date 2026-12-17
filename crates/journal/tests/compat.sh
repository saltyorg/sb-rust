#!/usr/bin/env bash
# Journal files from before an upgrade: a host upgraded from an older
# Ubuntu keeps its archived journal files, and journalctl reads them. Each
# OLD release's own systemd writes the files; each NEW (supported)
# release's journalctl then reads them, alone and merged with files its
# own systemd writes, next to sb-journal (the `journal` example).
# Unprivileged containers: no systemd as PID 1.
#
#   [SBJ_BIN=binary] crates/journal/tests/compat.sh [OLD... [-- NEW...]]
#
# Defaults: OLD 22.04 20.04 18.04 (systemd 249, 245 and 237); NEW every
# row of rules.rs RELEASES. A NEW of IMAGE=RELEASE is a canary, as in
# compare.sh: the example gets its mapped row as `--release`.
#
# Stage 1, per OLD release: systemd-journal-remote writes gen-export's
# entries (compressed, and with --compress=no: the older journal-remote
# has no per-file compression or hash choice), and the release's
# systemd-journald, run standalone, writes a persistent journal across a
# rotation and is stopped cleanly, leaving archived and active files.
# 22.04's journal-remote also writes a file whose realtime steps back
# (10, 50, 5 and 45 s), which only journald 249 and older write.
#
# Stage 2, per OLD and NEW pair:
# - each old fixture read alone (compare.sh's fixture checks);
# - an old fixture merged with a later generation of entries written by
#   NEW's journal-remote, read as one directory (`-D`);
# - an upgraded host: the old journal directory and machine id in place,
#   NEW's journald started on it and writing across a rotation, and the
#   local journal read by tail, `-u` and identifier;
# - the stepped-back file paged forward after a cursor at 40 s, against
#   NEW's journalctl (decision 10's bisect, Difference 18).
#
# Containers (sbj-compat-..., or $SBJ_PREFIX-compat-...) are removed on
# exit; their files stay in target/journal-compat. Stage 1's root writes
# them and hands them back to the caller, so a caller that isn't root (a
# CI runner) can remove them, as the next run does; the run fails if any
# is left that the caller can't remove. Two runs in one tree must not
# overlap: they share both. Needs Docker, and cross unless
# SBJ_BIN is set (example.sh builds the example in sb's build image); the
# host runs the example, so it needs 22.04's glibc or newer.
set -euo pipefail

# The example: SBJ_BIN, or a build in sb's build image (example.sh), before
# the cd below, so a relative SBJ_BIN works too.
# shellcheck source=example.sh
. "$(dirname "$0")/example.sh"
sbj_bin
cd "$(dirname "$0")/../../.."
old=()
new=()
while [ $# -gt 0 ] && [ "$1" != -- ]; do
  old+=("$1")
  shift
done
[ $# -gt 0 ] && shift
new=("$@")
[ ${#old[@]} -gt 0 ] || old=(22.04 20.04 18.04)

[ ${#new[@]} -gt 0 ] || mapfile -t new < <("$bin" releases | cut -d' ' -f1)
checks=$PWD/crates/journal/tests/checks.sh
work=${SBJ_COMPAT_DIR:-$PWD/target/journal-compat}
owner=$(id -u):$(id -g)
logdir=$(mktemp -d)

containers=()
# shellcheck disable=SC2317 # called by the EXIT trap
cleanup() {
  for c in "${containers[@]}"; do docker rm -f "$c" >/dev/null 2>&1 || true; done
  rm -rf "$logdir"
}
trap cleanup EXIT

# The packages and paths every release's container needs.
# shellcheck disable=SC2317 # called through run
setup() {
  cat <<'EOS'
set -u -o pipefail
export DEBIAN_FRONTEND=noninteractive
# shellcheck source=lib.sh
. /lib.sh
apt_install systemd systemd-journal-remote || {
  echo "  FAIL  ${3:-$1} (compat $*): apt_install failed" >&2
  exit 2
}
# shellcheck source=checks.sh
. /checks.sh
remote=$(first_of /usr/lib/systemd/systemd-journal-remote /lib/systemd/systemd-journal-remote)
jd=$(first_of /usr/lib/systemd/systemd-journald /lib/systemd/systemd-journald)
coredump_uid
# The release's journald, standalone, until its persistent journal is up.
# Standalone, journald 237, 245 and 255 were seen to keep writing to /run
# after `journalctl --flush` until the next rotation. The flag a booted
# host's flush leaves makes them write to /var from the start, as after
# boot; the flush then has nothing to move.
start_journald() {
  mkdir -p /run/systemd/journal
  touch /run/systemd/journal/flushed
  start_jd "$jd" sb-probe
  jpid=$jdpid
  # Kept as a smoke test only: with the flag set it returns at once.
  journalctl --flush >/dev/null 2>&1 || bad "journalctl --flush"
  [ -f "/var/log/journal/$mid/system.journal" ] || bad "flush: no persistent system.journal"
}
# Entries like compare.sh's live ones: ANSI, long (compressed) and plain,
# with a rotation halfway.
write_entries() { # identifier count
  local i
  for i in $(seq 1 "$2"); do
    case $((i % 4)) in
      0) printf '\033[32mgreen %s\033[0m\n' "$i" ;;
      1) printf 'long %s %s\n' "$i" "$(head -c 3000 /dev/zero | tr '\0' x)" ;;
      *) printf 'plain %s\n' "$i" ;;
    esac | systemd-cat -t "$1" -p $((i % 8))
    if [ "$i" = $(($2 / 2)) ]; then
      rotate
    fi
  done
  sleep 1
}
# SIGUSR2 rotates on every release (systemd-journald(8)); 237's
# `journalctl --rotate` goes through PID 1 and fails in a container.
rotate() {
  local before after
  before=$(find "/var/log/journal/$mid" -name 'system@*.journal' | wc -l)
  kill -USR2 "$jpid"
  # Up to 30 s: on a loaded host journald took more than 5 s to archive
  # after SIGUSR2. The wait only ends early; it checks nothing more or
  # less.
  for _ in $(seq 1 300); do
    after=$(find "/var/log/journal/$mid" -name 'system@*.journal' | wc -l)
    [ "$after" -gt "$before" ] && return
    sleep 0.1
  done
  bad "rotate: no file archived ($before -> $after)"
}
# write_entries' numbered lines from one identifier in /var. Counted by
# line start: 249's journald was seen to split some 3000-byte lines from
# systemd-cat into several entries, a different number each run.
count_lines() { # identifier
  journalctl -D /var/log/journal -q -t "$1" -o cat --all | grep -c -E '^(plain|long|.\[32mgreen) [0-9]+'
}
EOS
}

# Stage 1, in the old release's container: its files into /out, from the
# export streams gen_exports writes into /out/gen. Nothing here runs the
# example, which the older releases' glibc can't load (example.sh): stage 2
# checks the files' integrity.
# shellcheck disable=SC2317 # called through run
produce() {
  setup
  cat <<'EOS'
rel=$1
echo "$rel (writer): $(journalctl --version | head -1)"
mkdir -p /out/fx
for variant in compressed:--compress=yes plain:--compress=no; do
  name=${variant%%:*}
  "$remote" "${variant#*:}" --output="/out/fx/$name.journal" - < /out/gen/in.export >/dev/null 2>&1 ||
    bad "$name: journal-remote failed"
done
if [ "$rel" = 22.04 ]; then
  mkdir -p /out/stepback
  "$remote" --output=/out/stepback/stepback.journal - < /out/gen/s.export >/dev/null 2>&1 ||
    bad "stepback: journal-remote failed"
fi
systemd-machine-id-setup >/dev/null 2>&1
mid=$(cat /etc/machine-id)
mkdir -p /var/log/journal
start_journald
write_entries sb-old 300
# A clean stop, as on the shutdown before an upgrade: the active file
# stays system.journal, for the newer journald to take over (it renames
# it to an archived .journal~ file, refusing to append to an older header).
kill -TERM "$jpid"
wait "$jpid" 2>/dev/null
n=$(count_lines sb-old)
[ "$n" = 300 ] || bad "old journald: $n of 300 lines in /var"
files /var/log/journal
cp -a /var/log/journal /out/journal || bad "copy out the journal"
# Last: stage 2 runs only for an old release whose machine id is there.
[ $fail = 0 ] && { cp /etc/machine-id /out/machine-id || bad "copy out the machine id"; }
exit $fail
EOS
}

# Stage 2, in a supported release's container, with stage 1's files at
# /old (read-only).
# shellcheck disable=SC2317 # called through run
upgrade() {
  setup
  cat <<'EOS'
was=$1
rel=$2
image=$3
want=$4
echo "$was files on $image ($rel rules): $(journalctl --version | head -1)"
systemd_check "$image" "$rel" "$want"
mkdir -p /fx /mix && cd /fx || exit 2
for f in /old/fx/*.journal; do
  name="$was $(basename "$f" .journal)"
  integrity "$name" --file "$f"
  fixture_checks "$name" "$rel" "--file $f" "--file $f" 1
done
if [ -f /old/stepback/stepback.journal ]; then
  stepback_checks "$was stepback" "$rel" /old/stepback/stepback.journal
fi
# Merged: a later generation of entries from this release's writer, and
# few enough that `-u` last 500 and the page back reach into the old file.
/sbj gen-export --entries 300 --generation 1 > new.export
"$remote" --output=/mix/new.journal - < new.export >/dev/null 2>&1 || bad "merge: journal-remote failed"
cp /old/fx/compressed.journal /mix/old.journal || bad "merge: copy the old file"
integrity "$was+$rel merged" --directory /mix
fixture_checks "$was+$rel merged" "$rel" "-D /mix" "--directory /mix" 1
# Both files were read: the whole check had both generations.
n=$(journalctl -D /mix -q -o export | grep -c '^__CURSOR=')
[ "$n" = 3300 ] || bad "merge: journalctl read $n of 3300 entries"

# The upgraded host: the old journal and machine id, this release's
# journald on top.
cp /old/machine-id /etc/machine-id || bad "host: copy the machine id"
mid=$(cat /etc/machine-id)
integrity "$was live journal" --directory /old/journal
mkdir -p /var/log/journal
cp -a "/old/journal/$mid" /var/log/journal/ || bad "host: copy the old journal"
# The old system.journal is already there, so start_journald's check
# proves nothing here: the new entries must be in /var.
start_journald
write_entries sb-new 200
# Stopped before reading, so nothing is written between the two sides.
kill -TERM "$jpid"
wait "$jpid" 2>/dev/null
# Every numbered line reached /var, and nothing stayed in /run.
n=$(count_lines sb-new)
[ "$n" = 200 ] || bad "new journald: $n of 200 lines in /var"
[ -z "$(ls /run/log/journal/*/ 2>/dev/null)" ] || bad "new journald: files left in /run"
integrity "$was->$rel host" --directory /var/log/journal
files /var/log/journal
journalctl -o json --all -q > e.json || bad "journalctl host whole"
sbj_tail "$rel" -n 100000000 > a.json || bad "sbj host whole"
check "$was->$rel host whole (local files)" e.json a.json
# 200 new entries and journald's own: the last 500 reach the old files.
journalctl -o json --all -q -n 500 > e.json || bad "journalctl host last 500"
sbj_tail "$rel" -n 500 > a.json || bad "sbj host last 500"
check "$was->$rel host last 500" e.json a.json
journalctl -o json --all -q -n 200 SYSLOG_IDENTIFIER=sb-old > e.json || bad "journalctl host old identifier"
sbj_tail "$rel" -n 200 --match SYSLOG_IDENTIFIER=sb-old > a.json || bad "sbj host old identifier"
check "$was->$rel host, old identifier" e.json a.json
journalctl -o json --all -q -n 400 SYSLOG_IDENTIFIER=sb-old SYSLOG_IDENTIFIER=sb-new > e.json || bad "journalctl host both identifiers"
sbj_tail "$rel" -n 400 --match SYSLOG_IDENTIFIER=sb-old --match SYSLOG_IDENTIFIER=sb-new > a.json ||
  bad "sbj host both identifiers"
check "$was->$rel host, both identifiers" e.json a.json
# `-u` on the local journal (not --file, so 26.04's coredump term applies
# as on a host): the old fixture in the machine's directory, with the
# merged generation beside it.
cp /old/fx/compressed.journal "/var/log/journal/$mid/remote-old.journal" || bad "host: copy the old fixture"
cp /mix/new.journal "/var/log/journal/$mid/remote-new.journal" || bad "host: copy the new fixture"
# Difference 1 where this row hits it: 26.04's journalctl takes the old
# fixture's uid-1000 coredumps when the systemd-coredump user doesn't
# resolve.
unit_whole "$was->$rel host" "" 0 1 hu.whole
if d1_applies 0; then
  tail -n 500 hu.whole > e.json
else
  journalctl -u demo.service -o json --all -q -n 500 > e.json || bad "journalctl host -u"
fi
sbj_tail "$rel" -u demo.service -n 500 > a.json || bad "sbj host -u"
check "$was->$rel host -u last 500 (local files)" e.json a.json
exit $fail
EOS
}

run() { # container image script args...
  local c=$1 image=$2 script=$3
  shift 3
  containers+=("$c")
  docker rm -f "$c" >/dev/null 2>&1 || true
  docker run -d --name "$c" --memory 4g --cpus 2 -v "$bin:/sbj:ro" -v "$checks:/checks.sh:ro" \
    -v "${checks%/*}/lib.sh:/lib.sh:ro" "${mounts[@]}" \
    "ubuntu:$image" sleep 3600 >/dev/null
  docker exec -i "$c" bash -s -- "$@" < <("$script")
}

# Stage 1's export streams, written on the host: the example is built
# against the oldest supported release's glibc (example.sh), which the
# older releases' containers don't have.
gen_exports() { # dir
  mkdir -p "$1"
  "$bin" gen-export --entries 3000 > "$1/in.export"
  "$bin" gen-boot --boot cccccccccccccccccccccccccccccccc --prefix s --realtime-s 10,50,5,45 > "$1/s.export"
}

# Release numbers only: each names a directory the loop below deletes.
for o in "${old[@]}"; do
  [[ $o =~ ^[0-9]+\.[0-9]+$ ]] || { echo "$o: not a release"; exit 2; }
done

# Paths under DIR not handed back to its caller: not its own, or a
# directory it can't write to, and find's errors on any it can't read.
# A root caller can remove anything, so only a caller that isn't root
# finds one.
not_removable() { # dir
  find "$1" \( ! -user "$(id -u)" -o -type d ! -writable \) -print 2>&1 || true
}

# Concurrency cap for Stage 2 pairs (defaults to half host CPUs, clamped 2..9;
# an explicit SBJ_JOBS >= 1 is honoured as-is).
if [ -n "${SBJ_JOBS:-}" ]; then
  jobs=$SBJ_JOBS
  [ "$jobs" -ge 1 ] || jobs=1
else
  jobs=$(($(nproc 2>/dev/null || echo 4) / 2))
  [ "$jobs" -ge 2 ] || jobs=2
  [ "$jobs" -le 9 ] || jobs=9
fi

status=0
# Stage 1: build all OLD fixtures concurrently.
s1_pids=()
s1_logs=()
for i in "${!old[@]}"; do
  o=${old[$i]}
  rm -rf "${work:?}/$o"
  mkdir -p "$work/$o"
  gen_exports "$work/$o/gen"
  c=${SBJ_PREFIX:-sbj}-compat-${o/./}
  containers+=("$c")
  log="$logdir/s1-$i.log"
  s1_logs+=("$log")
  (
    rc=0
    mounts=(-v "$work/$o:/out")
    run "$c" "$o" produce "$o" || rc=1
    # Whatever produce's result: the container's root wrote the files.
    docker exec "$c" chown -R "$owner" /out || { echo "$o: files not handed back to $owner"; rc=1; }
    exit "$rc"
  ) >"$log" 2>&1 &
  s1_pids+=("$!")
done
for i in "${!s1_pids[@]}"; do
  wait "${s1_pids[$i]}" || status=1
  cat "${s1_logs[$i]}"
done

# Stage 2: run all (OLD, NEW) pairs concurrently, bounded by $jobs.
# Track remaining PIDs explicitly and reap each PID once with `wait -n -p`
# (safe on Bash 5.1 and 5.2+ where wait -n removes reaped jobs from the table).
declare -A s2_active=()
s2_logs=()
pair_idx=0
for o in "${old[@]}"; do
  [ -f "$work/$o/machine-id" ] || continue
  for n in "${new[@]}"; do
    image=${n%%=*}
    rel=${n#*=}
    want=$("$bin" releases | awk -v r="$rel" '$1 == r { print $2 }')
    if [ -z "$want" ]; then
      echo "$n: $rel is not a row of rules.rs RELEASES"
      status=1
      continue
    fi
    while [ "${#s2_active[@]}" -ge "$jobs" ]; do
      done_pid=
      rc=0
      wait -n -p done_pid "${!s2_active[@]}" || rc=$?
      [ "$rc" = 0 ] || status=1
      [ -n "$done_pid" ] && unset 's2_active[$done_pid]'
    done
    c="${SBJ_PREFIX:-sbj}-compat-${o/./}-on-${image/./}"
    containers+=("$c")
    log="$logdir/s2-$pair_idx.log"
    pair_idx=$((pair_idx + 1))
    s2_logs+=("$log")
    (
      mounts=(-v "$work/$o:/old:ro")
      run "$c" "$image" upgrade "$o" "$rel" "$image" "$want"
    ) >"$log" 2>&1 &
    s2_active[$!]=1
  done
done
while [ "${#s2_active[@]}" -gt 0 ]; do
  done_pid=
  rc=0
  wait -n -p done_pid "${!s2_active[@]}" || rc=$?
  [ "$rc" = 0 ] || status=1
  [ -n "$done_pid" ] && unset 's2_active[$done_pid]'
done
for log in "${s2_logs[@]}"; do
  cat "$log"
done
for o in "${old[@]}"; do
  left=$(not_removable "$work/$o")
  [ -z "$left" ] || { printf '%s: not removable by %s:\n%s\n' "$o" "$owner" "$left"; status=1; }
done
exit $status
