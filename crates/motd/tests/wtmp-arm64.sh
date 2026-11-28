#!/usr/bin/env bash
# Last login's wtmp layout on arm64 (motd spec, "Last login, from wtmp";
# Testing, "Container matrix"): glibc's `struct utmp` is 400 bytes there,
# with a 64-bit time at 344, where amd64's is 384 bytes. On each release's
# arm64 root under QEMU user-mode, sshd writes the records and sb's
# aarch64 build reads them.
#
#   SBA_BIN=<aarch64 sb> [SBA_PREFIX=name] [SBA_DOCKER_OPTS=options] \
#     crates/motd/tests/wtmp-arm64.sh [RELEASE]...
#
# Default: 22.04 24.04 26.04. SBA_BIN is the aarch64 production build
# (check.sh full makes it: target/cross-gnu/aarch64-unknown-linux-gnu/production/sb).
# Each release runs in a throwaway ubuntu:26.04 container
# ($SBA_PREFIX-<release>, default sba-<release>) with QEMU user-mode,
# which unpacks the release's arm64 ubuntu-base root and enters it as root
# of a user namespace with a binfmt_misc handler of its own
# (scripts/ci-rehearsal/rootfs.sh; the host's handlers are untouched:
# docs/platform-notes/binfmt-misc-user-namespaces.md). There sshd is
# installed from the release's archive (the arm64 root has no seeds:
# sshd is the writer under test) and run without PAM, which a user
# namespace can't give its loginuid; a user logs in over SSH twice, once
# logged out and once left logged in. The checks: wtmp's size is a
# multiple of 400 bytes, and sb's Last login is the open login's record
# (its user, source and date), with the end `last -w` gives it where the
# release has `last`. In the user namespace the session's
# /proc/<pid>/loginuid reads 4294967295 (PAM is off, and an unset or
# unmapped loginuid reads as -1), so by `last`'s `is_phantom` the open
# login reads gone, for `last` and sb alike: `sbuser at <date> from
# 127.0.0.2`; the root has no journal for its end. Needs Docker
# and network for the root and the packages; the container is removed on
# exit.
set -euo pipefail

cd "$(dirname "$0")/../../.."
bin=${SBA_BIN:-}
prefix=${SBA_PREFIX:-sba}
releases=("$@")
[ ${#releases[@]} -gt 0 ] || releases=(22.04 24.04 26.04)
if [ -z "$bin" ] || [ ! -x "$bin" ]; then echo "SBA_BIN must be the aarch64 sb" >&2; exit 2; fi
work=$(mktemp -d)
containers=()
# shellcheck disable=SC2317 # called by the EXIT trap
cleanup() {
  for c in "${containers[@]}"; do docker rm -fv "$c" >/dev/null 2>&1 || true; done
  rm -rf "$work"
}
trap cleanup EXIT
cp "$bin" "$work/sb"
# Readable from the user namespace, whose root isn't the host's.
chmod 755 "$work" "$work/sb"

# Runs in the arm64 root, as the namespace's root.
cat >"$work/inner.sh" <<'EOS'
set -u -o pipefail
rel=$1
fail=0
check() {
  if [ "$2" = "$3" ]; then echo "  ok    $1"; else
    echo "  FAIL  $1"; echo "        sb:       $2"; echo "        expected: $3"; fail=1
  fi
}
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null && apt-get install -y -qq --no-install-recommends openssh-server openssh-client >/var/tmp/apt.log 2>&1 \
  || { echo "  FAIL  openssh didn't install"; tail -5 /var/tmp/apt.log; exit 1; }
echo "$rel arm64: $(uname -m), glibc $(dpkg-query -W -f='${Version}' libc6), openssh $(dpkg-query -W -f='${Version}' openssh-server)"
useradd -m -s /bin/bash sbuser
usermod -p '*' sbuser
mkdir -p /run/sshd /root/.ssh /home/sbuser/.ssh
chmod 0755 /run/sshd
ssh-keygen -A >/dev/null
ssh-keygen -q -t ed25519 -N "" -f /root/.ssh/id_ed25519
cp /root/.ssh/id_ed25519.pub /home/sbuser/.ssh/authorized_keys
chown -R sbuser: /home/sbuser/.ssh
chmod 700 /home/sbuser/.ssh
touch /var/log/wtmp
# A devpts of the namespace's own: sshd chowns each session's pty to the
# user, which the container's devpts refuses the namespace's root.
mount -t devpts -o newinstance,ptmxmode=0666,mode=0620,gid=5 devpts /dev/pts
mount --bind /dev/pts/ptmx /dev/ptmx
/usr/sbin/sshd -p 2222 -o UsePAM=no -o PidFile=/run/sshd.pid -o ListenAddress=127.0.0.1 -E /var/tmp/sshd.log
o="-p 2222 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/var/tmp/known_hosts -o LogLevel=ERROR"
# shellcheck disable=SC2086
ssh -tt -b 127.0.0.1 $o sbuser@127.0.0.1 "sleep 1" </dev/null >/var/tmp/ssh1.log 2>&1
sleep 2
# shellcheck disable=SC2086
(setsid ssh -tt -b 127.0.0.2 $o sbuser@127.0.0.1 "sleep 600" </dev/null >/var/tmp/ssh2.log 2>&1 &)
for _ in $(seq 1 60); do [ "$(stat -c %s /var/log/wtmp)" -ge 800 ] && break; sleep 1; done
sleep 2
size=$(stat -c %s /var/log/wtmp)
echo "  note  wtmp: $size bytes"
if [ "$size" -gt 0 ] && [ $((size % 400)) -eq 0 ]; then echo "  ok    wtmp holds whole 400-byte records"; else
  echo "  FAIL  wtmp's size $size is no multiple of 400"; fail=1
  for f in /var/tmp/ssh1.log /var/tmp/ssh2.log /var/tmp/sshd.log; do echo "$f:"; tail -n 5 "$f"; done 2>&1 | sed 's/^/        /'; fi
shown=$(SB_LOG_DIR=/tmp/sb-log NO_COLOR=1 /w/sb motd --title '' --login | sed -n 's/^Last login: *//p')
echo "  note  sb: $shown"
case $shown in
  "sbuser at "*" from 127.0.0.2") echo "  ok    the open login's record" ;;
  *) echo "  FAIL  not the open login's record"; fail=1 ;;
esac
if command -v last >/dev/null; then
  first=$(last -w -n 5 | grep -v '^reboot' | head -1)
  echo "  note  last -w: $first"
  read -r user _ from day mon date time _ <<<"$first"
  case $first in
    *"still logged in"*) want="$user at $day $mon $date $time (still logged in) from $from" ;;
    *"gone - no logout"*) want="$user at $day $mon $date $time from $from" ;;
    *) want="(last -w: $first)" ;;
  esac
  check "against last -w" "$shown" "$want"
fi
kill "$(cat /run/sshd.pid)" 2>/dev/null || true
exit $fail
EOS
chmod 644 "$work/inner.sh"

status=0
for rel in "${releases[@]}"; do
  name="$prefix-${rel/./}"
  containers+=("$name")
  # shellcheck disable=SC2086 # SBA_DOCKER_OPTS is a list of options.
  docker run --rm --name "$name" ${SBA_DOCKER_OPTS:-} \
    --security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined \
    -v "$PWD/scripts/ci-rehearsal:/r:ro" -v "$work:/w:ro" ubuntu:26.04 bash -c "
      set -e
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq >/dev/null
      apt-get install -y -qq --no-install-recommends qemu-user ca-certificates curl gpgv ubuntu-keyring util-linux util-linux-extra >/dev/null 2>&1
      bash /r/rootfs.sh fetch $rel arm64 /rootfs >/dev/null
      ROOTFS_BINDS=/w bash /r/rootfs.sh enter arm64 /rootfs bash /w/inner.sh $rel" || status=1
done
exit $status
