#!/usr/bin/env bash
# sb motd's sources on each supported Ubuntu release's DEFAULT install
# (motd spec, Testing, "Container matrix"; the results are
# docs/platform-notes/motd-sources.md): sb must read nothing a default
# server lacks (the maintainer, 2026-11-28).
#
#   [SBM_BIN=binary] [SBM_PREFIX=name] [SBM_DOCKER_OPTS=options] \
#     crates/motd/tests/matrix.sh [RELEASE]...
#
# Default: 22.04 24.04 26.04. SBM_BIN is an sb built on the oldest
# release (default target/debug/sb). Each container ($SBM_PREFIX-<release>,
# default sbm-<release>) gets the seeds of a default server install,
# `ubuntu-minimal ubuntu-standard ubuntu-server openssh-server`, and
# nothing else, then boots systemd. Beyond the seeds the test adds only
# its own: a synthetic user (a passwordless sudoer, so `sb motd` run by
# that user relaunches as root as on a Saltbox host), test units, an
# update-motd.d script, a tmpfs and a bind mount.
#
# Checks, in sb-go's texts:
# - Last login under pam_motd, at real SSH logins as the user and as root
#   from 127.0.0.1 to 127.0.0.4, each a source of its own: it shows the
#   login before (sshd writes wtmp after the PAM session), ended
#   (`until HH:MM (duration)`: wtmp's logout on 22.04 and 24.04, logind's
#   journal entries on 26.04, which records no logout), and on 26.04
#   without an end after the login that left a process running (its
#   session is still closing); a command without a terminal (127.0.0.5)
#   sees the open login from 127.0.0.4, still logged in.
# - A dropped client (the client killed) and a killed session (logind
#   kills its processes) each read ended, on every release; a user's
#   forged "Removed session" entry for an open session is passed over
#   (logind's entries carry journald's trusted `_SYSTEMD_UNIT` and `_UID`),
#   and that session, killed later, read on a journal of many entries,
#   timed.
# - Last login and User Sessions run by hand, as root and as the user,
#   against logind's own sessions (busctl: the login classes, not
#   closing) and, where the release has it, `last -w -n 5`.
# - Services against systemctl: a running, a failed and two timer-started
#   services (a monotonic and a calendar timer), the next run within a
#   minute of `systemctl list-timers`' own.
# - Distribution, Kernel, Uptime, Disk Usage and GPU against
#   lsb_release, uname, uptime -p, df and lspci, where the seeds bring
#   them (a missing tool is a note, not a check).
# - With dbus stopped (its socket too): User Sessions reads
#   `No active sessions`, Services its error line, Last login as before.
#
# The container is not privileged: it gets CAP_SYS_ADMIN and no AppArmor
# profile only so that its systemd can remount its own cgroup (private
# cgroup namespace) writable and the test can mount; /sys and /proc/sys
# stay read-only and no device is passed. It is capped at 2 CPUs and
# 3 GB, and removed on exit with its anonymous volume; SBM_DOCKER_OPTS
# adds `docker run` options, such as `--cpuset-cpus`. Needs Docker and the
# ubuntu:<release> images (pulled on first use); the packages come from
# Ubuntu's archive. Nothing of the run is kept.
set -euo pipefail

cd "$(dirname "$0")/../../.."
bin=${SBM_BIN:-target/debug/sb}
prefix=${SBM_PREFIX:-sbm}
releases=("$@")
[ ${#releases[@]} -gt 0 ] || releases=(22.04 24.04 26.04)
[ -x "$bin" ] || { echo "no sb binary at $bin (cargo build -p sb)" >&2; exit 2; }

containers=()
# shellcheck disable=SC2317 # called by the EXIT trap
cleanup() {
  for c in "${containers[@]}"; do docker rm -fv "$c" >/dev/null 2>&1 || true; done
}
trap cleanup EXIT

# The container's PID 1: the seeds of a default server install, then
# systemd. The install's log is kept in the container for the report.
boot='
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq ubuntu-minimal ubuntu-standard ubuntu-server openssh-server >/var/tmp/install.log 2>&1
echo "install status $?" >>/var/tmp/install.log
touch /var/tmp/installed
mount -o remount,rw /sys/fs/cgroup
exec /sbin/init'

# Runs inside the container, as root, with sb at /sb.
inner() {
  cat <<'EOS'
set -u -o pipefail
rel=$1
fail=0
check() { # name, sb's value, the expected value
  if [ "$2" = "$3" ]; then echo "  ok    $1"; else
    echo "  FAIL  $1"; echo "        sb:       $2" | sed '2,$s/^/                  /'
    echo "        expected: $3" | sed '2,$s/^/                  /'; fail=1
  fi
}
note() { echo "  note  $*"; }
# sb's value for sections, plain, each key and its padding removed.
sb() {
  NO_COLOR=1 SB_LOG_DIR=/tmp/sb-log /sb motd --title '' "$@" | sed -E -e '/^$/d' -e 's/^[A-Za-z][A-Za-z ]*:  +//' -e 's/^ +//'
}
systemctl is-system-running --wait >/dev/null 2>&1 || systemctl --failed --no-legend
tail -1 /var/tmp/install.log | grep -qx 'install status 0' || { echo "  FAIL  the seeds didn't install"; tail -5 /var/tmp/install.log; exit 1; }
echo "$rel: $(systemctl --version | head -1); glibc $(dpkg-query -W -f='${Version}' libc6); openssh $(dpkg-query -W -f='${Version}' openssh-server)"
for p in wtmpdb libpam-wtmpdb lastlog2; do
  if dpkg-query -W -f='${db:Status-Abbrev}' "$p" 2>/dev/null | grep -q '^ii'; then echo "  FAIL  $p is installed: not a default install"; fail=1; fi
done
note "on the default install: last $(command -v last || echo missing), lsb_release $(command -v lsb_release || echo missing), lspci $(command -v lspci || echo missing), uptime $(command -v uptime || echo missing)"

# The units Services shows: Saltbox's prefix, one running, one failed,
# and two started by a timer, one monotonic and one on the calendar.
mk() { printf '%s\n' "$2" >"/etc/systemd/system/$1"; }
mk saltbox_managed_sbm_web.service $'[Service]\nExecStart=/bin/sleep infinity'
mk saltbox_managed_sbm_crash.service $'[Service]\nExecStart=/bin/false'
mk saltbox_managed_sbm_job.service $'[Service]\nType=oneshot\nExecStart=/bin/true'
mk saltbox_managed_sbm_job.timer $'[Timer]\nOnActiveSec=2h'
mk saltbox_managed_sbm_daily.service $'[Service]\nType=oneshot\nExecStart=/bin/true'
mk saltbox_managed_sbm_daily.timer $'[Timer]\nOnCalendar=*-*-* 03:00:00'
systemctl daemon-reload
systemctl start saltbox_managed_sbm_web.service saltbox_managed_sbm_job.timer saltbox_managed_sbm_daily.timer
systemctl start saltbox_managed_sbm_crash.service 2>/dev/null || true

# sb as Saltbox's 01-motd runs it (without the banner): from update-motd.d
# under pam_motd, during each login.
cat >/etc/update-motd.d/99-sbm <<'EOM'
#!/bin/sh
n=$(ls /var/tmp/sbm-at-login.* 2>/dev/null | wc -l)
NO_COLOR=1 SB_LOG_DIR=/tmp/sb-log /sb motd --title '' --login --sessions >"/var/tmp/sbm-at-login.$n" 2>&1
EOM
chmod 755 /etc/update-motd.d/99-sbm

useradd -m -s /bin/bash sbuser
echo 'sbuser ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/sbuser
mkdir -p /root/.ssh /home/sbuser/.ssh
ssh-keygen -q -t ed25519 -N "" -f /root/.ssh/id_ed25519
cp /root/.ssh/id_ed25519.pub /home/sbuser/.ssh/authorized_keys
cp /root/.ssh/id_ed25519.pub /root/.ssh/authorized_keys
chown -R sbuser: /home/sbuser/.ssh
chmod 700 /home/sbuser/.ssh
systemctl start ssh.socket >/dev/null 2>&1 || true
systemctl start ssh >/dev/null 2>&1 || true
o="-o StrictHostKeyChecking=no -o UserKnownHostsFile=/var/tmp/known_hosts -o LogLevel=ERROR -o ConnectTimeout=10"
# Each ssh's stdout (the login's terminal) and stderr go to
# /var/tmp/ssh.<source's last octet>.out and .err, the container's own;
# a failed login says so, and a run that failed ends with them and
# sshd's journal.
ssh_said() {
  for f in /var/tmp/ssh.*.err /var/tmp/ssh.*.out; do [ -s "$f" ] && sed "s|^|        ${f#/var/tmp/}: |" "$f"; done
  journalctl -u 'ssh*' --no-pager -o cat -n 20 2>&1 | sed 's/^/        sshd: /'
}
trap '[ "$fail" = 0 ] || { echo "  what ssh and sshd said:"; ssh_said; }' EXIT
ssh_failed() { # source's last octet, ssh's status
  echo "  FAIL  the login from 127.0.0.$1: ssh exited $2"; fail=1
}
wait_for() { # the login's motd run (0 the first)
  for _ in $(seq 1 40); do [ -s "/var/tmp/sbm-at-login.$1" ] && return 0; sleep 0.25; done
  echo "  FAIL  login $(($1 + 1)) ran no motd"; fail=1
}
# 1: the user, logged out. 2: the user, logged out with a process left
# running (its session stays, closing). 3: root, logged out. 4: the
# user, still logged in. 5: the user, a command without a terminal.
# shellcheck disable=SC2086
ssh -tt -b 127.0.0.1 $o sbuser@127.0.0.1 "sleep 1" </dev/null >/var/tmp/ssh.1.out 2>/var/tmp/ssh.1.err || ssh_failed 1 $?
wait_for 0; sleep 2
# shellcheck disable=SC2086
ssh -tt -b 127.0.0.2 $o sbuser@127.0.0.1 "nohup sleep 600 >/dev/null 2>&1 & sleep 1" </dev/null >/var/tmp/ssh.2.out 2>/var/tmp/ssh.2.err || ssh_failed 2 $?
wait_for 1; sleep 1
# shellcheck disable=SC2086
ssh -tt -b 127.0.0.3 $o root@127.0.0.1 "sleep 1" </dev/null >/var/tmp/ssh.3.out 2>/var/tmp/ssh.3.err || ssh_failed 3 $?
wait_for 2; sleep 2
# shellcheck disable=SC2086
(setsid ssh -tt -b 127.0.0.4 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh.4.out 2>/var/tmp/ssh.4.err &)
wait_for 3; sleep 1
# shellcheck disable=SC2086
(setsid ssh -b 127.0.0.5 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh.5.out 2>/var/tmp/ssh.5.err &)
wait_for 4; sleep 2

# Under pam_motd, each login's Last login is the login before it.
at_login() { sed -n 's/^Last login: *//p' "/var/tmp/sbm-at-login.$1"; }
check "at login 1 under pam_motd" "$(at_login 0)" "No recent logins"
ended() { # user, source: the login before, ended
  echo "$1 at <date> until <time> (00:0x) from $2"
}
closing() { # user, source: the login before, its session still closing
  case $rel in
    22.04 | 24.04) ended "$1" "$2" ;;
    *) echo "$1 at <date> from $2" ;;
  esac
}
shape() { sed -E -e 's/ at [A-Z][a-z]{2} [A-Z][a-z]{2} [0-9]{1,2} [0-9]{2}:[0-9]{2}/ at <date>/' \
  -e 's/until [0-9]{2}:[0-9]{2} \(00:0[0-9]\)/until <time> (00:0x)/'; }
check "at login 2 under pam_motd" "$(at_login 1 | shape)" "$(ended sbuser 127.0.0.1)"
check "at login 3 (root) under pam_motd" "$(at_login 2 | shape)" "$(closing sbuser 127.0.0.2)"
check "at login 4 under pam_motd" "$(at_login 3 | shape)" "$(ended root 127.0.0.3)"
check "a command without a terminal under pam_motd" "$(at_login 4 | shape)" "sbuser at <date> (still logged in) from 127.0.0.4"
for n in 0 1 2 3 4; do sed "s/^/  note  at login $((n + 1)) under pam_motd: /" "/var/tmp/sbm-at-login.$n"; done

# logind's own count: the sessions of a login's class, not closing.
logind_count() {
  local count=0 p class state
  for p in $(busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListSessions | grep -o '"/org/freedesktop/login1/session/[^"]*"' | tr -d '"'); do
    class=$(busctl get-property org.freedesktop.login1 "$p" org.freedesktop.login1.Session Class | cut -d'"' -f2)
    state=$(busctl get-property org.freedesktop.login1 "$p" org.freedesktop.login1.Session State | cut -d'"' -f2)
    case $class in manager | manager-early | background) continue ;; esac
    [ "$state" = closing ] || count=$((count + 1))
  done
  echo "$count"
}
in_words() { case $1 in 0) echo "No active sessions" ;; 1) echo "1 active session" ;; *) echo "$1 active sessions" ;; esac; }
[ "$(busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListSessions | grep -c .)" -ge 1 ] || fail=1
sessions=$(in_words "$(logind_count)")
check "sessions (root)" "$(sb --sessions)" "$sessions"
check "sessions (the user, through sudo)" "$(cd /tmp && runuser -u sbuser -- env NO_COLOR=1 /sb motd --title '' --sessions | sed -E -e '/^$/d' -e 's/^[A-Za-z][A-Za-z ]*:  +//')" "$sessions"
note "sessions: $sessions (the open login, the command without a terminal; the closing one and the service manager left out)"

# The open login's start, from logind (its session's Timestamp), in
# sb-go's date.
open_session=$(for p in $(busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListSessions | grep -o '"/org/freedesktop/login1/session/[^"]*"' | tr -d '"'); do
  [ "$(busctl get-property org.freedesktop.login1 "$p" org.freedesktop.login1.Session RemoteHost | cut -d'"' -f2)" = 127.0.0.4 ] && echo "$p"; done | head -1)
began=$(busctl get-property org.freedesktop.login1 "$open_session" org.freedesktop.login1.Session Timestamp | awk '{print int($2 / 1000000)}')
login_text="sbuser at $(date -u -d "@$began" '+%a %b %-d %H:%M') (still logged in) from 127.0.0.4"
check "last login (root)" "$(sb --login)" "$login_text"
check "last login (the user, through sudo)" "$(cd /tmp && runuser -u sbuser -- env NO_COLOR=1 /sb motd --title '' --login | sed -E -e '/^$/d' -e 's/^[A-Za-z][A-Za-z ]*:  +//')" "$login_text"
if command -v last >/dev/null; then
  first=$(last -w -n 5 | grep -v '^reboot' | head -1)
  read -r user _ from day mon date time _ <<<"$first"
  check "last login against last -w" "$(sb --login)" "$user at $day $mon $date $time (still logged in) from $from"
else
  note "no last on this release: the reference is logind's session"
fi

# logind's session from a source, and the wait for it to be gone.
session_from() {
  for s in $(loginctl list-sessions --no-legend | awk '{print $1}'); do
    [ "$(loginctl show-session -p RemoteHost --value "$s" 2>/dev/null)" = "$1" ] && echo "$s"
  done | head -1
}
until_gone() { for _ in $(seq 1 60); do loginctl show-session "$1" >/dev/null 2>&1 || return 0; sleep 0.25; done; }
# A dropped client and a killed session: each the newest login, ended.
newest_ended() { # source, how it ended
  check "last login after $2" "$(sb --login | shape)" "$(ended sbuser "$1")"
}
# shellcheck disable=SC2086
ssh -tt -b 127.0.0.6 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh.6.out 2>/var/tmp/ssh.6.err &
client=$!
sleep 3
dropped=$(session_from 127.0.0.6)
kill -9 "$client"
until_gone "$dropped"
sleep 1
newest_ended 127.0.0.6 "a dropped client"
# The killed session: its leader and every process in it, as an OOM kill
# or an administrator's kill would end it; logind then removes it.
# shellcheck disable=SC2086
(setsid ssh -tt -b 127.0.0.7 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh.7.out 2>/var/tmp/ssh.7.err &)
sleep 3
killed=$(session_from 127.0.0.7)
loginctl kill-session "$killed" --signal=KILL
until_gone "$killed"
sleep 1
newest_ended 127.0.0.7 "a killed session"
# logind's entries carry journald's trusted fields, and a user's forged
# removal of an open session (`logger --journald`, its catalogue ID and
# fields) neither ends it nor is taken for its end: the session, killed
# over a minute later, ends at its real removal.
trusted=$(journalctl -o json MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66 _SYSTEMD_UNIT=systemd-logind.service _UID=0 | grep -c .)
if [ "$trusted" -ge 1 ]; then echo "  ok    logind's new-session entries carry _SYSTEMD_UNIT and _UID ($trusted)"; else
  echo "  FAIL  no logind new-session entry with _SYSTEMD_UNIT=systemd-logind.service _UID=0"; fail=1; fi
# shellcheck disable=SC2086
(setsid ssh -tt -b 127.0.0.8 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh.8.out 2>/var/tmp/ssh.8.err &)
sleep 3
victim=$(session_from 127.0.0.8)
leader=$(loginctl show-session -p Leader --value "$victim")
printf 'MESSAGE_ID=3354939424b4456d9802ca8333ed424a\nSESSION_ID=%s\nLEADER=%s\nMESSAGE=Removed session %s.\n' "$victim" "$leader" "$victim" \
  | runuser -u sbuser -- logger --journald
journalctl --sync
forgeries=$(journalctl -o json MESSAGE_ID=3354939424b4456d9802ca8333ed424a SESSION_ID="$victim" _UID="$(id -u sbuser)" | grep -c .)
note "forged removals of session $victim in the journal: $forgeries"
sleep 65
loginctl kill-session "$victim" --signal=KILL
until_gone "$victim"
sleep 1
forged_text=$(sb --login)
case $forged_text in
  *" from 127.0.0.8") ;;
  *) echo "  FAIL  the forged-entry login isn't the newest: $forged_text"; fail=1 ;;
esac
if [ "$forgeries" -ge 1 ] && echo "$forged_text" | grep -Eq 'until [0-9]{2}:[0-9]{2} \(00:01\)'; then
  echo "  ok    a forged removal is passed over ($forged_text)"; else
  echo "  FAIL  a forged removal: $forged_text (forgeries $forgeries)"; fail=1; fi
# The journal's lookup on a journal of many entries: 200,000 more lines,
# journald's rate limit off for them; the line timed by hand, five times.
mkdir -p /etc/systemd/journald.conf.d
printf '[Journal]\nRateLimitIntervalSec=0\n' >/etc/systemd/journald.conf.d/sbm.conf
systemctl restart systemd-journald
for _ in $(seq 1 40); do seq 1 5000 | logger -t sbm-fill; done
journalctl --sync
times=$(for _ in 1 2 3 4 5; do
  start=$(date +%s%N); sb --login >/dev/null; echo $(( ($(date +%s%N) - start) / 1000000 )); done | sort -n | tr '\n' ' ')
note "last login on a journal of $(journalctl -q --no-pager | wc -l) entries: ${times}ms (five runs, sorted)"
newest_ended 127.0.0.8 "a killed session, on the larger journal"
median=$(echo "$times" | awk '{print $3}')
if [ "$median" -lt 1000 ]; then echo "  ok    last login within a second on the larger journal"; else
  echo "  FAIL  last login took ${median}ms"; fail=1; fi

# Services against systemctl.
state() { systemctl show -p ActiveState --value "$1"; }
services=$(sb --systemd)
note "services: $(echo "$services" | tr '\n' '|')"
line_of() { echo "$services" | grep "^$1 "; }
check "service running" "$(line_of sbm_web | sed -E 's/ +/ /g; s/ • [0-9].*$//')" "sbm_web $(state saltbox_managed_sbm_web.service)/running"
check "service failed" "$(line_of sbm_crash | sed -E 's/ +/ /g')" "sbm_crash $(state saltbox_managed_sbm_crash.service)"
# The next runs: sb's `next in`, within a minute of list-timers' own.
seconds() { # sb-go's Nd Nh, Nh Nm, Nm Ns, Ns
  local total=0 part
  for part in $1; do
    case $part in *d) total=$((total + ${part%d} * 86400)) ;; *h) total=$((total + ${part%h} * 3600)) ;; *m) total=$((total + ${part%m} * 60)) ;; *s) total=$((total + ${part%s})) ;; esac
  done
  echo "$total"
}
for timer in sbm_job sbm_daily; do
  text=$(line_of "$timer" | sed -E 's/ +/ /g')
  next=$(systemctl list-timers --all --output=json | python3 -c "import json,sys; print(next(t['next'] for t in json.load(sys.stdin) if t['unit']=='saltbox_managed_$timer.timer'))")
  left=$(( next / 1000000 - $(date +%s) ))
  shown=$(seconds "$(echo "$text" | sed -n 's/.* • next in //p')")
  case $text in
    "$timer scheduled • timer active/waiting • next in "*) ;;
    *) echo "  FAIL  $timer: $text"; fail=1; continue ;;
  esac
  if [ $((shown - left)) -le 60 ] && [ $((left - shown)) -le 60 ]; then echo "  ok    $timer next run (sb ${shown}s, list-timers ${left}s)"; else
    echo "  FAIL  $timer next run: sb ${shown}s, list-timers ${left}s"; fail=1; fi
done

# A tmpfs (skipped by sb-go's filter), and the volume at /sbm-volume
# bound again under a name with a space (one device twice).
mkdir -p /mnt/sbm-tmpfs /sbm-volume/source "/mnt/sbm bind"
mount -t tmpfs tmpfs /mnt/sbm-tmpfs
mount --bind /sbm-volume/source "/mnt/sbm bind"
if command -v lsb_release >/dev/null; then
  check distro "$(sb --distro)" "$(lsb_release -ds) ($(lsb_release -cs))"
else note "no lsb_release: Distribution unchecked"; fi
check kernel "$(sb --kernel)" "$(uname -r)"
up_sb=$(sb --uptime); up_tool=$(uptime -p | sed 's/^up //')
[ "$up_sb" = "$up_tool" ] || { up_sb=$(sb --uptime); up_tool=$(uptime -p | sed 's/^up //'); }
check uptime "$up_sb" "$up_tool"
# df as sb-go ran it plus `-x squashfs`, with its /dev, /sys, /proc and
# /run rows dropped.
df_rows=$(df -H -x tmpfs -x overlay -x fuse.mergerfs -x fuse.rclone -x squashfs --output=target,pcent,size 2>/dev/null \
  | tail -n +2 | awk '{size=$NF; pc=$(NF-1); $NF=""; $(NF-1)=""; sub(/ +$/, ""); print $0 "|" pc "|" size}' \
  | grep -Ev '^/(dev|sys|proc|run)(/|\|)' | sort)
sb_rows=$(NO_COLOR=1 SB_LOG_DIR=/tmp/sb-log /sb motd --title '' --disk | grep 'used out of' | sed -e 's/^Disk Usage://' -e 's/^ *//' \
  | sed -E 's/^(.*[^ ]) +([0-9]+%) used out of +([^ ]+)$/\1|\2|\3/' | sort)
check disk "$sb_rows" "$df_rows"
if command -v lspci >/dev/null; then
  gpu_tool=$(lspci 2>/dev/null | grep -E 'VGA compatible controller|3D controller|Display controller' \
    | cut -d: -f3- | sed 's/^ *//' \
    | grep -viE 'ASPEED|Matrox MGA|Cirrus Logic|XGI|Silicon Motion|Hisilicon|ServerEngines|Nuvoton|Pilot' || true)
  check gpu "$(sb --gpu)" "$gpu_tool"
else note "no lspci: GPU unchecked"; fi

# dbus stopped, its socket too: the bus's two sections read their error
# states, Last login as before.
before=$(sb --login)
systemctl stop dbus.socket dbus.service 2>/dev/null
sleep 1
check "sessions with dbus stopped" "$(sb --sessions)" "No active sessions"
services_down=$(sb --systemd)
case $services_down in
  "Error: error getting services: failed to list systemd services: connect to the system bus: "*) echo "  ok    services with dbus stopped" ;;
  *) echo "  FAIL  services with dbus stopped: $services_down"; fail=1 ;;
esac
note "services with dbus stopped: $services_down"
check "last login with dbus stopped" "$(sb --login)" "$before"
exit $fail
EOS
}

status=0
for rel in "${releases[@]}"; do
  name="$prefix-${rel/./}"
  containers+=("$name")
  docker rm -f "$name" >/dev/null 2>&1 || true
  # shellcheck disable=SC2086 # SBM_DOCKER_OPTS is a list of options.
  docker run -d --rm --name "$name" --cpus 2 --memory 3g ${SBM_DOCKER_OPTS:-} \
    --cgroupns=private --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
    --tmpfs /run --tmpfs /run/lock -v /sbm-volume "ubuntu:$rel" sh -c "$boot" >/dev/null
  booted=no
  for _ in $(seq 1 600); do
    docker exec "$name" sh -c '[ -e /var/tmp/installed ] && [ "$(ps -o comm= -p 1)" = systemd ]' 2>/dev/null && { booted=yes; break; }
    sleep 1
  done
  if [ "$booted" = no ]; then
    echo "$rel: FAIL  systemd did not boot within 600 s"
    # What there is to show: a container that is gone has neither.
    docker exec "$name" tail -5 /var/tmp/install.log 2>&1 | sed 's/^/        install: /' || true
    docker logs --tail 20 "$name" 2>&1 | sed 's/^/        container: /' || true
    status=1
    docker rm -fv "$name" >/dev/null 2>&1 || true
    continue
  fi
  docker cp "$bin" "$name:/sb" >/dev/null
  docker exec "$name" bash -c "$(inner)" inner "$rel" || status=1
  docker rm -fv "$name" >/dev/null 2>&1 || true
done
exit $status
