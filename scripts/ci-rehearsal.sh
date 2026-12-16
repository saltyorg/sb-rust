#!/usr/bin/env bash
# The CI rehearsal: ci.yml's `task` job on each of its runners, in
# containers made the way GitHub's runners are, so that what only a
# runner shows fails here and not on a push (the maintainer, 2026-11-25).
#
#   scripts/ci-rehearsal.sh [--rebuild] [--arch amd64|arm64] [--base REV] [RUNNER...]
#   scripts/ci-rehearsal.sh --containers [--tag VERSION] [--rebuild]
#   scripts/ci-rehearsal.sh [--containers] --fits
#
# --containers rehearses release.yml's `containers` job instead (the
# by-hand container suites a release runs: the completion shells, the
# journal matrix, the install-script containers), opt-in, before each
# release tag (release spec, "Release channels", CI) and at check.sh full
# when a suite or the job changed; about 75 to 90 minutes. Its runner is
# the job's (ubuntu-26.04), its Docker a docker:29-dind sidecar, run
# privileged (root in it is the host's) on a network of its own, its API
# for TLS clients only, the runner holding the client certificate,
# sharing the runner's /home/runner
# (the checkout under /home/runner/work, and the cargo and rustup homes
# cross mounts into its build container) at the same path, so every bind
# mount the job makes names the same files in the daemon; the runner gets
# the sidecar's docker CLI and plugins, and DOCKER_HOST naming it. The
# push is a tag push (--tag, 1.0.0-rc.1 by default): `github.ref_name` is
# the tag, as SB_VERSION is built from it. The job's "A stable release
# exists" probe asks GitHub without a token (scripts/release.sh released),
# so the install-script containers run as on the tag, their live --repair
# cases only once saltyorg/sb-rust has a stable release. What it can't
# reproduce, on top of the list below: a runner's own daemon (the
# sidecar's storage and network are its own, its images pulled cold each
# run).
#
# RUNNER: a runner label of the job's matrix (ubuntu-24.04, ...); by
# default its amd64 runners, which check.sh full runs too. arm64 is an
# opt-in, off by default, for reproducing an arm-specific problem:
# `--arch arm64` or an arm runner's label (ubuntu-24.04-arm). Its runs are
# emulated, hours long, and QEMU's quirks fail tests that pass on GitHub's
# native arm runners, which prove arm64 after a push
# (docs/platform-notes/binfmt-misc-user-namespaces.md; the maintainer,
# 2026-11-25). --rebuild makes the images again (they are kept as a
# cache, below).
#
# What it reproduces:
# - the runner: Ubuntu's release and architecture, GitHub's image's apt
#   packages, git, python3 and rustup
#   (scripts/ci-rehearsal/provision.sh), a non-root `runner` user with
#   passwordless sudo, its home /home/runner at 0750, the checkout at
#   /home/runner/work/sb-rust/sb-rust, the runner's variables,
#   /etc/resolv.conf as systemd-resolved's link into /run
#   (RESOLVER_LAYOUT, below);
# - the job: scripts/ci-rehearsal/job.py reads ci.yml and runs the job's
#   steps as the runner does, each `run` step as written and each action
#   from its repository at the pinned commit (install-action's binaries,
#   setup-node, setup-python, rust-cache), so the tools come at
#   ci.yml's versions the way CI installs them, and check.sh task runs
#   with the command and environment ci.yml gives it, as root through
#   sudo, as a push to main does: the push's earlier commit (its event's
#   `before`, which ci.yml judges it against) is HEAD, so the push is the
#   working tree's changes, or REV with --base (check.sh full gives its
#   own base);
# - the tree: HEAD with the working tree's changes (tracked, and
#   untracked but not ignored, as check.sh reads them) committed on top,
#   taken once at the start, so every runner checks the same tree; the
#   repository (and a worktree's common git directory) is bound in
#   read-only and cloned.
#
# Root: on amd64, the container's, as on a runner the VM's: the job's
# root through sudo, as the gate's own runs on this host are, with the
# capabilities its sandbox and tests use (CAP_SYS_ADMIN, CAP_NET_ADMIN,
# CAP_SYS_PTRACE) and AppArmor off, so the container is no boundary
# beyond the gate's own: root there can remount and write what root on
# the host can. That root also runs what the job downloads, which the
# gate's own runs don't: the pinned actions, install-action's binaries,
# the setup actions' builds, rustup, the PPA's git, each checked as CI
# checks it and no more. On arm64, a user namespace's whose ids are
# 100000-165535
# on the host (scripts/ci-rehearsal/rootfs.sh), with every capability
# over its own namespaces and none over the host's; its programs run
# under QEMU user-mode, through a binfmt_misc handler in that namespace's
# own instance, the host's handlers left as they are: everything
# emulated, builds included, several times slower than amd64, and
# timing-sensitive tests see that. What needs the initial namespace's
# capabilities differs there: a write clears a file's setuid bit, which
# root keeps (CAP_FSETID, Linux's setattr_should_drop_suidgid), so
# sb-config's owner_and_mode_are_kept_as_root fails on arm64 alone.
#
# What it can't reproduce: systemd (the container has none; check.sh's
# sandbox hides it in CI too); a VM's kernel (the host's is shared);
# on arm64, a VM's root (above); the runner image's other preinstalled
# software and its toolcache's prebuilt Node and Python (the setup actions
# download the same builds); the GitHub token (actions run without one,
# so `github.token` is empty and API calls are anonymous); rust-cache's
# cache service (every run is a cold build); the post steps; the
# runner's CPU count and speed (the container's caps below), so the
# job's timeout-minutes is only printed.
#
# The containers run under Docker's own cgroups, outside a scope around
# this script, so they are capped here, each on the first three quarters
# of the host's CPUs, at the lowest CPU weight and I/O weight, with no
# swap. Their CPU quotas and memory limits add up to no more than the
# limits of the cgroup this script runs in (a systemd-run scope's: the
# lowest cpu.max and memory.max on its path), or without one, half the
# host's CPUs and memory:
# - the containers job's runner gets a small fixed share, 2 CPUs and
#   4 GB: it drives, and builds and tests nothing itself. Its steps run
#   rustup's toolchain install, cross's host side, the docker CLI, bash
#   and job.py; every build and suite container they start (cross's
#   production build, the journal example's cross build, the completion
#   shells, the journal matrix, the install-script containers) runs in
#   its Docker sidecar (DOCKER_HOST), in the sidecar's cgroup, nested
#   under it. Decided as two CPUs, so the toolchain's unpack and a
#   client don't wait on each other, and 4 GB, room for that unpack and
#   the clients with no build in it;
# - the task job's runners and the containers job's sidecar split the
#   rest equally, 32 GB each at most: the sidecar is the containers
#   job's runner-sized share, and takes what the equal split leaves over
#   too, so never less than a task runner's. Their
#   floor is decided as a GitHub-hosted runner's 4 CPUs and half its
#   16 GB, 8 GB: 2 GB a CPU for the builds and the tests, the page
#   cache past the limit reclaimed rather than ending the container.
# The task job's runners run three at once (PARALLEL), so ci.yml's three
# amd64 runners together; the containers job's runner runs with its
# sidecar. A caller that runs more than one rehearsal at once in its
# limits says how many runner-sized shares (SB_REHEARSAL_RUNNERS: task
# runners and sidecars) and drivers (SB_REHEARSAL_DRIVERS: the containers
# job's runners) share them in all, this run's own included (check.sh
# full, the task job's and the containers job's together: four and one);
# by default this run's own. When the runner-sized shares at once can't
# each have their floor, this run's take the floor and fewer run at once,
# the others' counted at their floor too; when not even one can, the
# rehearsal can't run (2). SB_REHEARSAL_CPUS and SB_REHEARSAL_MEMORY_GB
# set each runner-sized share instead (not below the floor). --fits
# prints the split and exits 0 when every runner-sized share at once gets
# its floor, 1 when not, running nothing. SB_REHEARSAL_CGROUP names
# another cgroup directory to read the limits from (the floor guard's
# tests). Logs: target/ci-rehearsal/<runner>.log.
# Exit: 0 every runner passed, 1 one failed, 2 the rehearsal could not
# run.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
workflow=.github/workflows/ci.yml
job=task
here=scripts/ci-rehearsal
out=target/ci-rehearsal
# The launcher image: arm64's x86_64 host side, and the reader of
# ci.yml.
LAUNCHER_FROM=ubuntu:26.04
LAUNCHER_PACKAGES="qemu-user ca-certificates curl gpgv ubuntu-keyring python3 python3-yaml util-linux util-linux-extra"
# The task job's runners at once: ci.yml's three amd64 runners together.
PARALLEL=3
# The containers' shares (above): the containers job's runner's, and the
# floor of a runner-sized share (a task runner, the sidecar).
DRIVER_CPUS=2
DRIVER_GB=4
RUNNER_MIN_CPUS=4
RUNNER_MIN_GB=8

die() {
  echo "ci-rehearsal: $*" >&2
  exit 2
}

# The containers this run made, removed on exit whatever happened.
names=()
declare -A runner_sum=()
cleanup() {
  local n
  # With their volumes: the containers' anonymous ones (the sidecar's
  # /var/lib/docker).
  for n in "${names[@]}"; do docker rm -fv "$n" >/dev/null 2>&1 || true; done
  for n in "${volumes[@]}"; do docker volume rm "$n" >/dev/null 2>&1 || true; done
  for n in "${networks[@]}"; do docker network rm "$n" >/dev/null 2>&1 || true; done
  if [[ -n ${tree:-} ]]; then rm -rf -- "$tree"; fi
}
volumes=()
networks=()
# The runner container's options for the containers job's daemon (set
# by containers_daemon, in the main shell, so its cleanup sees what it
# made); none for ci.yml's job.
daemon_args=()

# The containers job's Docker (--containers): DIND, the docker:29-dind
# image the sidecar runs, privileged, pinned to its multi-architecture
# index's digest (29.10.2, read 2026-12-15), which Renovate follows
# (.github/renovate.json); its CLI and plugins are copied out of it once a
# run, for the runner.
DIND=docker:29-dind@sha256:ff6bd2b68a433ad63bb88db1db2087d0e6d1a5a913b3ca42dfe3cb3bd6475881
# containers_daemon LABEL: starts LABEL's sidecar daemon and its network
# and shared /home/runner volume, and sets `daemon_args` to the runner
# container's options for them. Waits until the daemon answers.
containers_daemon() {
  local label=$1 base="sb-rehearsal-$$-$1" n
  local net="$base-net" vol="$base-home" dind="$base-dind" certs="$base-certs"
  docker network create "$net" >/dev/null || die "could not make the network $net"
  networks+=("$net")
  # The volume starts as the runner image's /home/runner (Docker copies an
  # image's content into an empty named volume it mounts), so the runner
  # keeps its home, its rustup and its 0750 mode.
  docker volume create "$vol" >/dev/null || die "could not make the volume $vol"
  volumes+=("$vol")
  names+=("$base-seed")
  docker run --rm -v "$vol:/home/runner" "${job_caps[@]}" --name "$base-seed" "${image_of[$label]}" true ||
    die "could not seed $vol from ${image_of[$label]}"
  docker volume create "$certs" >/dev/null || die "could not make the volume $certs"
  volumes+=("$certs")
  names+=("$dind")
  # Privileged, as dind needs: root in it is root on the host. Its API
  # takes TLS clients only (https://hub.docker.com/_/docker, "TLS": the
  # image makes a CA, a server and a client certificate under
  # DOCKER_TLS_CERTDIR), so another process that reaches the bridge it
  # sits on, the host's or a container's, can't drive it; the runner gets
  # the client's certificate and key, read-only.
  docker run -d --privileged --name "$dind" --hostname docker --network "$net" --network-alias docker \
    -e DOCKER_TLS_CERTDIR=/certs -v "$certs:/certs/client" "${sidecar_caps[@]}" -v "$vol:/home/runner" "$DIND" >/dev/null ||
    die "could not start $dind"
  for n in $(seq 1 120); do
    docker exec "$dind" docker info >/dev/null 2>&1 && break
    if ((n == 120)) || [[ $(docker inspect -f '{{.State.Running}}' "$dind" 2>/dev/null) != true ]]; then
      docker logs --tail 30 "$dind" >&2 || true
      die "$dind's daemon never answered"
    fi
    sleep 1
  done
  mkdir -p "$out/dind-cli"
  if ! docker cp "$dind:/usr/local/bin/docker" "$out/dind-cli/docker" >/dev/null ||
    ! docker cp "$dind:/usr/local/libexec/docker/cli-plugins" "$out/dind-cli/" >/dev/null; then
    die "could not copy $DIND's docker CLI"
  fi
  daemon_args=(--network "$net" -e DOCKER_HOST=tcp://docker:2376 -e DOCKER_TLS_VERIFY=1
    -e DOCKER_CERT_PATH=/certs/client -v "$certs:/certs/client:ro" -v "$vol:/home/runner"
    -v "$root/$out/dind-cli/docker:/usr/local/bin/docker:ro"
    -v "$root/$out/dind-cli/cli-plugins:/usr/local/libexec/docker/cli-plugins:ro")
}

# commit_image TAG NAME: the stopped container NAME as the image TAG
# (REPOSITORY:PREFIX<hash>); the repository's other tags with the same
# PREFIX and no further dash, older images of the same kind, go (left
# when Docker refuses: an image another one was made from).
#
# The containers that make an image run with --init: an init as their
# PID 1 passes on the SIGTERM their attached docker client passes on
# (--sig-proxy), where a shell as PID 1 ignores it ("A process running
# as PID 1 inside a container is treated specially by Linux: it ignores
# any signal with the default action":
# https://docs.docker.com/reference/cli/docker/container/run/#attach,
# #init), so a stopped rehearsal ends its build and cleans up, not after
# the build. The image saved is the same: the init is the container's
# option, not its configuration's.
commit_image() {
  local tag=$1 name=$2 repo prefix old
  docker commit "$name" "$tag" >/dev/null || die "could not save $tag"
  docker rm "$name" >/dev/null || true
  repo=${tag%%:*}
  prefix=${tag#*:}
  prefix=${prefix%"${prefix##*-}"}
  while IFS= read -r old; do
    if [[ $old == "$repo:$prefix"* && ${old#"$repo:$prefix"} != *-* && $old != "$tag" ]]; then
      docker rmi "$old" >/dev/null 2>&1 || echo "ci-rehearsal: left $old (in use)"
    fi
  done < <(docker images "$repo" --format '{{.Repository}}:{{.Tag}}')
}

# image_lock TAG: waits until no other rehearsal in this checkout is
# making the image TAG, then holds it for this one, until image_unlock:
# flock(1) on a file of the output directory, one per image
# (https://man7.org/linux/man-pages/man1/flock.1.html). check.sh full
# runs the task job's and the containers job's rehearsals at once, both
# with ubuntu-26.04's runner, and two runs making one image would make it
# twice and write the same build log; each run waits only for the images
# it uses. An exit, die's included, closes the lock.
image_lock() {
  local file
  file="$out/locks/${1//[:\/]/_}.lock"
  mkdir -p "$out/locks"
  exec {lock_fd}>"$file"
  if ! flock -n "$lock_fd"; then
    echo "ci-rehearsal: waiting for another rehearsal to finish making $1"
    flock "$lock_fd" || die "could not lock $file"
  fi
}
image_unlock() {
  flock -u "$lock_fd"
  exec {lock_fd}>&-
}

ensure_launcher() {
  if ((rebuild == 0)) && docker image inspect "$launcher" >/dev/null 2>&1; then return; fi
  image_lock "$launcher"
  # Made by another rehearsal while this one waited.
  if ((rebuild == 0)) && docker image inspect "$launcher" >/dev/null 2>&1; then
    image_unlock
    return
  fi
  local name="sb-rehearsal-build-$$-launcher" log="$out/launcher.build.log"
  names+=("$name")
  echo "ci-rehearsal: making $launcher ($log)"
  docker run --init --name "$name" "${caps[@]}" -e DEBIAN_FRONTEND=noninteractive "$LAUNCHER_FROM" bash -c \
    "apt-get update && apt-get install -y --no-install-recommends $LAUNCHER_PACKAGES && rm -rf /var/lib/apt/lists/*" \
    >"$log" 2>&1 || {
    tail -n 30 "$log" >&2
    die "could not make $launcher"
  }
  commit_image "$launcher" "$name"
  image_unlock
}

# ensure_runner RELEASE ARCH: sets `image` to the runner image, made
# first if missing (or --rebuild): amd64, ubuntu:<release> provisioned;
# arm64, the launcher with the runner's root filesystem at /rootfs,
# unpacked and provisioned in its user namespace.
ensure_runner() {
  local release=$1 arch=$2 name log status=0
  image="sb-rust-rehearsal/runner:$release-$arch-${runner_sum[$arch]}"
  if ((rebuild == 0)) && docker image inspect "$image" >/dev/null 2>&1; then return; fi
  image_lock "$image"
  if ((rebuild == 0)) && docker image inspect "$image" >/dev/null 2>&1; then
    image_unlock
    return
  fi
  name="sb-rehearsal-build-$$-$release-$arch"
  log="$out/ubuntu-$release-$arch.build.log"
  names+=("$name")
  echo "ci-rehearsal: making $image ($log)"
  if [[ $arch == amd64 ]]; then
    docker run --init --name "$name" "${caps[@]}" -v "$root/$here:/src:ro" "ubuntu:$release" \
      bash /src/provision.sh "$release" "$arch" >"$log" 2>&1 || status=$?
  else
    docker run --init --name "$name" "${caps[@]}" "${arm64_privileges[@]}" -v "$root/$here:/src:ro" "$launcher" \
      bash -c "bash /src/rootfs.sh fetch $release $arch /rootfs && bash /src/rootfs.sh enter $arch /rootfs bash /src/provision.sh $release $arch" \
      >"$log" 2>&1 || status=$?
  fi
  if ((status != 0)); then
    tail -n 30 "$log" >&2
    die "could not make $image"
  fi
  commit_image "$image" "$name"
  image_unlock
}

# The runners' /etc/resolv.conf, made first in each runner's container:
# on a runner it is systemd-resolved's symlink to
# /run/systemd/resolve/stub-resolv.conf, the mode systemd recommends
# (https://www.freedesktop.org/software/systemd/man/latest/systemd-resolved.service.html,
# "/etc/resolv.conf"; https://github.com/actions/runner-images/issues/4863
# shows the runners on resolved's stub, 127.0.0.53, and
# https://github.com/actions/runner-images/issues/798 replaces the link
# with `ln -sf`), and in check.sh's sandbox, whose /run is empty, the link
# leads nowhere. Docker's file, a copy of the host's bound onto
# /etc/resolv.conf (https://docs.docker.com/engine/network/#dns-services),
# becomes the link's target, so the container's name servers stay. Only
# ever inside the container: a string here, never a script a host could
# run. /etc/nsswitch.conf is a plain file on the runners, as it is here.
# A layout that fails is a rehearsal that could not run (2), not a
# failed job.
RESOLVER_LAYOUT='set -e
mkdir -p /run/systemd/resolve
cat /etc/resolv.conf >/run/systemd/resolve/stub-resolv.conf
if mountpoint -q /etc/resolv.conf; then umount /etc/resolv.conf; fi
ln -sfn ../run/systemd/resolve/stub-resolv.conf /etc/resolv.conf'

# run_one LABEL: the job on LABEL in a container of its image. First the
# runners' resolver layout, then the job runner's own tests, on that
# image's Python.
run_one() {
  local label=$1 name="sb-rehearsal-$$-$1" inner
  local layout_cmd=(bash -c "$RESOLVER_LAYOUT")
  local test_cmd=(python3 -B -m unittest discover --start-directory "/src/$here" --pattern 'test_*.py')
  local job_cmd=(python3 -B "/src/$here/job.py" run "/src/$workflow" "$job" "$label" --src /src --rev "$rev"
    --before "$before" --patch "/src/$tree/worktree.patch" --untracked "/src/$tree/untracked.tar"
    ${tag:+--tag "$tag"})
  inner="$(printf '%q ' "${layout_cmd[@]}") || exit 2; $(printf '%q ' "${test_cmd[@]}") && $(printf '%q ' "${job_cmd[@]}")"
  if [[ ${arch_of[$label]} == amd64 ]]; then
    docker run --rm --init --name "$name" --hostname rehearsal "${job_caps[@]}" "${amd64_privileges[@]}" \
      "${daemon_args[@]}" -v "$root:/src:ro" "${git_mount[@]}" "${image_of[$label]}" bash -c "$inner"
  else
    docker run --rm --init --name "$name" --hostname rehearsal "${job_caps[@]}" "${arm64_privileges[@]}" \
      -v "$root:/src:ro" "${git_mount[@]}" -e ROOTFS_BINDS="${git_common:-}" "${image_of[$label]}" \
      bash "/src/$here/rootfs.sh" enter arm64 /rootfs bash -c "$inner"
  fi
}

# finished PID [STATUS]: records the run PID's result: STATUS, when
# `wait -n` has reaped it already, else its own.
finished() {
  local pid=$1 status=${2:-} l
  if [[ -z $status ]]; then
    status=0
    wait "$pid" || status=$?
  fi
  l=${label_of[$pid]}
  result[$l]=$status
  took[$l]=$((SECONDS - started[$pid]))
  echo "ci-rehearsal: $l: $(verdict "$status") in $((took[$l] / 60)) min"
}

# 2 is job.py's "could not run" (a workflow it can't run, a failed
# checkout), 125 Docker's.
verdict() {
  case $1 in
  0) echo passed ;;
  2 | 125) echo "could not run ($1)" ;;
  *) echo "failed ($1)" ;;
  esac
}

# The whole run is a function, read before any of it runs: editing this
# file while a rehearsal runs (hours, for arm64) can't change that run.
main() {
  cd "$root"
  rebuild=0
  containers=0
  local fits_only=0
  # The containers job's logs apart from the task job's.
  log_prefix=''
  tag=''
  local wanted=() only='' base=HEAD
  while (($#)); do
    case $1 in
    --rebuild) rebuild=1 ;;
    --containers) containers=1 ;;
    --fits) fits_only=1 ;;
    --tag)
      [[ ${2:-} =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || die "--tag takes a release tag (1.0.0, 1.0.0-rc.1)"
      tag=$2
      shift
      ;;
    --base)
      [[ -n ${2:-} ]] || die "--base takes a revision"
      base=$2
      shift
      ;;
    --arch)
      [[ ${2:-} == amd64 || ${2:-} == arm64 ]] || die "--arch takes amd64 or arm64"
      only=$2
      shift
      ;;
    -h | --help)
      sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'
      exit 0
      ;;
    -*) die "unknown option $1" ;;
    *) wanted+=("$1") ;;
    esac
    shift
  done

  if ((containers)); then
    # release.yml's job, on amd64: its runner is ubuntu-26.04.
    if [[ -n $only && $only != amd64 ]] || ((${#wanted[@]})); then
      die "--containers takes no --arch or runners"
    fi
    workflow=.github/workflows/release.yml
    job=containers
    log_prefix=containers-
    only=amd64
    tag=${tag:-1.0.0-rc.1}
  elif [[ -n $tag ]]; then
    die "--tag goes with --containers"
  fi
  # The caps (CLAUDE.md, Running things; above), from this host's size and
  # the caller's limits: cgroup v2's cpu.max ("QUOTA PERIOD" or "max
  # PERIOD") and memory.max ("max" or bytes). Docker's cgroups are outside
  # the caller's, so the containers' caps are what keeps them within it.
  # https://docs.kernel.org/admin-guide/cgroup-v2.html#cpu-interface-files
  local cpus_all pinned total_cpus='' total_gb='' cg max period runners drivers own_runners own_drivers
  cpus_all=$(nproc --all)
  pinned=$((cpus_all * 3 / 4))
  ((pinned >= 1)) || pinned=1
  # The lowest limit on the path from this script's cgroup up to the root
  # bounds it, as std's available_parallelism reads the quota
  # (https://doc.rust-lang.org/std/thread/fn.available_parallelism.html).
  cg=${SB_REHEARSAL_CGROUP:-/sys/fs/cgroup$(awk -F: '$1 == "0" { print $3 }' /proc/self/cgroup)}
  while :; do
    if [[ -r $cg/cpu.max ]] && read -r max period <"$cg/cpu.max" && [[ $max =~ ^[0-9]+$ && $period =~ ^[1-9][0-9]*$ ]]; then
      max=$((max / period))
      if [[ -z $total_cpus ]] || ((max < total_cpus)); then total_cpus=$max; fi
    fi
    if [[ -r $cg/memory.max ]] && read -r max <"$cg/memory.max" && [[ $max =~ ^[0-9]+$ ]]; then
      max=$((max / 1024 / 1024 / 1024))
      if [[ -z $total_gb ]] || ((max < total_gb)); then total_gb=$max; fi
    fi
    [[ -f $cg/../cgroup.controllers ]] || break
    cg=$(cd "$cg/.." && pwd)
  done
  # Without a capped cgroup, two quarters of the host in all.
  total_cpus=${total_cpus:-$((cpus_all / 2))}
  total_gb=${total_gb:-$(($(awk '/^MemTotal:/ { print $2 }' /proc/meminfo) / 1024 / 1024 / 2))}
  if ((containers)); then own_runners=1 own_drivers=1; else own_runners=$PARALLEL own_drivers=0; fi
  runners=${SB_REHEARSAL_RUNNERS:-$own_runners}
  drivers=${SB_REHEARSAL_DRIVERS:-$own_drivers}
  [[ $runners =~ ^[1-9][0-9]*$ ]] || die "SB_REHEARSAL_RUNNERS is a whole number of runner-sized shares, 1 or more"
  [[ $drivers =~ ^(0|[1-9][0-9]*)$ ]] || die "SB_REHEARSAL_DRIVERS is a whole number of drivers"
  ((runners >= own_runners && drivers >= own_drivers)) ||
    die "SB_REHEARSAL_RUNNERS and SB_REHEARSAL_DRIVERS count this run's own too ($own_runners and $own_drivers)"
  local spare_cpus=$((total_cpus - drivers * DRIVER_CPUS)) spare_gb=$((total_gb - drivers * DRIVER_GB))
  local runner_cpus=$((spare_cpus / runners)) runner_gb=$((spare_gb / runners)) fits=1 at_once
  ((runner_gb <= 32)) || runner_gb=32
  # The sidecar, where the containers job's builds and suites run, takes
  # what the equal split leaves over too, 32 GB at most: never less than
  # a task runner.
  local sidecar_cpus=$((spare_cpus - (runners - 1) * runner_cpus)) sidecar_gb=$((spare_gb - (runners - 1) * runner_gb))
  ((sidecar_gb <= 32)) || sidecar_gb=32
  local split="of $total_cpus CPUs and $total_gb GB, $runners runner-sized share(s) at $runner_cpus CPUs and $runner_gb GB each"
  ((containers == 0)) || split+=", the sidecar's at $sidecar_cpus CPUs and $sidecar_gb GB"
  ((drivers == 0)) || split+=", $drivers driver(s) at $DRIVER_CPUS CPUs and $DRIVER_GB GB"
  if ((runner_cpus < RUNNER_MIN_CPUS || runner_gb < RUNNER_MIN_GB)); then
    fits=0
    split+="; below a runner's floor of $RUNNER_MIN_CPUS CPUs and $RUNNER_MIN_GB GB"
  fi
  if ((fits_only)); then
    echo "ci-rehearsal: $split"
    ((fits)) && exit 0
    exit 1
  fi
  if ((fits == 0)); then
    # Every runner at its floor, the others' too: as many of this run's
    # at once as the rest leaves room for.
    at_once=$((spare_cpus / RUNNER_MIN_CPUS))
    ((spare_gb / RUNNER_MIN_GB >= at_once)) || at_once=$((spare_gb / RUNNER_MIN_GB))
    at_once=$((at_once - (runners - own_runners)))
    ((at_once <= own_runners)) || at_once=$own_runners
    ((at_once >= 1)) || die "$split: not even one runner gets it"
    runner_cpus=$RUNNER_MIN_CPUS runner_gb=$RUNNER_MIN_GB sidecar_cpus=$RUNNER_MIN_CPUS sidecar_gb=$RUNNER_MIN_GB
    PARALLEL=$at_once
    split+="; $at_once at once at the floor"
  fi
  runner_cpus=${SB_REHEARSAL_CPUS:-$runner_cpus} sidecar_cpus=${SB_REHEARSAL_CPUS:-$sidecar_cpus}
  runner_gb=${SB_REHEARSAL_MEMORY_GB:-$runner_gb} sidecar_gb=${SB_REHEARSAL_MEMORY_GB:-$sidecar_gb}
  [[ $runner_cpus =~ ^[1-9][0-9]*$ && $runner_gb =~ ^[1-9][0-9]*$ ]] ||
    die "SB_REHEARSAL_CPUS and SB_REHEARSAL_MEMORY_GB are whole numbers"
  ((runner_cpus >= RUNNER_MIN_CPUS && runner_gb >= RUNNER_MIN_GB)) ||
    die "a runner needs $RUNNER_MIN_CPUS CPUs and $RUNNER_MIN_GB GB at least"
  echo "ci-rehearsal: $split"
  [[ $(uname -m) == x86_64 ]] || die "runs on an x86_64 host (arm64 is emulated from there)"
  command -v docker >/dev/null || die "docker not installed"
  # caps: a runner-sized share (the image builds, the task job's
  # runners); sidecar_caps: the containers job's sidecar's; job_caps: the
  # job's own runner, the small driver share for the containers job.
  caps=(--cpuset-cpus="0-$((pinned - 1))" --cpus="$runner_cpus" --cpu-shares=2 --blkio-weight=10
    --memory="${runner_gb}g" --memory-swap="${runner_gb}g" --ulimit nofile=65536:65536)
  sidecar_caps=(--cpuset-cpus="0-$((pinned - 1))" --cpus="$sidecar_cpus" --cpu-shares=2 --blkio-weight=10
    --memory="${sidecar_gb}g" --memory-swap="${sidecar_gb}g" --ulimit nofile=65536:65536)
  job_caps=("${caps[@]}")
  if ((containers)); then
    job_caps=(--cpuset-cpus="0-$((pinned - 1))" --cpus="$DRIVER_CPUS" --cpu-shares=2 --blkio-weight=10
      --memory="${DRIVER_GB}g" --memory-swap="${DRIVER_GB}g" --ulimit nofile=65536:65536)
  fi
  # amd64: the capabilities of the runner's root that the job uses:
  # check.sh's sandbox makes mounts and namespaces (unshare, mount, ip:
  # CAP_SYS_ADMIN and CAP_NET_ADMIN, with which Docker's seccomp profile
  # allows them), and the tests read root-run sb's /proc/<pid>/fd, which
  # sb, not dumpable as root, opens only to CAP_SYS_PTRACE (ptrace(2),
  # "Ptrace access mode checking"). AppArmor's docker-default profile
  # refuses mount whatever the capability.
  amd64_privileges=(--cap-add SYS_ADMIN --cap-add NET_ADMIN --cap-add SYS_PTRACE
    --security-opt apparmor=unconfined)
  # arm64: no capability added; the container's root runs rootfs.sh
  # alone, which makes the user namespace (unshare, and its mounts, which
  # Docker's seccomp and AppArmor profiles refuse), whose new /proc mounts
  # only where the container's isn't masked
  # (https://docs.docker.com/reference/cli/docker/container/run/#security-opt).
  arm64_privileges=(--security-opt seccomp=unconfined --security-opt apparmor=unconfined
    --security-opt systempaths=unconfined)

  # Images: named by the hash of what makes them, kept as a cache
  # (CONSTRAINTS.md, "Images the gate keeps"); an older one of the same
  # kind is removed when its successor is made.
  local sum
  sum=$(echo "$LAUNCHER_FROM $LAUNCHER_PACKAGES" | sha256sum)
  launcher="sb-rust-rehearsal/launcher:${sum:0:12}"
  # A runner image by what makes it: provision.sh, and for arm64 the
  # launcher and rootfs.sh too.
  sum=$(sha256sum <"$here/provision.sh")
  runner_sum[amd64]=${sum:0:12}
  sum=$({ echo "$launcher"; cat "$here/provision.sh" "$here/rootfs.sh"; } | sha256sum)
  runner_sum[arm64]=${sum:0:12}
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM

  mkdir -p "$out"
  ensure_launcher

  # The runners: job.py reads them from ci.yml.
  local matrix line label release arch
  mapfile -t matrix < <(docker run --rm "${caps[@]}" -v "$root:/src:ro" "$launcher" \
    python3 -B "/src/$here/job.py" runners "/src/$workflow" "$job")
  ((${#matrix[@]})) || die "$workflow's $job job lists no runners"
  declare -A release_of=() arch_of=() image_of=()
  local labels=()
  # amd64 unless arm64 is asked for.
  if [[ -z $only ]] && ((${#wanted[@]} == 0)); then only=amd64; fi
  for line in "${matrix[@]}"; do
    read -r label release arch <<<"$line"
    release_of[$label]=$release
    arch_of[$label]=$arch
    if [[ -z $only || $arch == "$only" ]]; then labels+=("$label"); fi
  done
  if ((${#wanted[@]})); then
    [[ -z $only ]] || die "--arch or runners, not both"
    for label in "${wanted[@]}"; do
      [[ -n ${release_of[$label]+x} ]] || die "$workflow's $job job has no runner $label (it has: ${!release_of[*]})"
    done
    labels=("${wanted[@]}")
  fi
  ((${#labels[@]})) || die "$workflow's $job job has no ${only:-} runner"

  # A linked worktree's .git names its common git directory: mounted too,
  # read-only at its own path (and bound into arm64's root), for the
  # clone.
  git_common=$(git rev-parse --path-format=absolute --git-common-dir)
  git_mount=()
  if [[ $git_common == "$root/.git" ]]; then
    git_common=''
  else
    git_mount=(-v "$git_common:$git_common:ro")
  fi

  # The tree, once for every runner: HEAD, the tracked changes' patch,
  # the untracked files (not ignored) in a tar; this run's own, removed on
  # exit.
  tree="$out/tree.$$"
  mkdir -p "$tree"
  rev=$(git rev-parse HEAD) || die "no HEAD"
  # The push's earlier commit, as ci.yml reads it (`github.event.before`).
  before=$(git rev-parse --verify --quiet "$base^{commit}") || die "--base $base is not a commit"
  git diff --binary --no-ext-diff --no-textconv HEAD -- >"$tree/worktree.patch" || die "could not save the tree's changes"
  # --verbatim-files-from: every name, one that starts with `-` too, is a
  # file, never an option; GNU tar 1.34 reads --null's names so already,
  # and the flag says it (GNU tar's manual, "--verbatim-files-from").
  git ls-files -z --others --exclude-standard -- ':!target/ci-rehearsal' |
    tar --null --verbatim-files-from --no-recursion -T - -cf "$tree/untracked.tar" ||
    die "could not save the untracked files"
  echo "ci-rehearsal: $rev with the working tree's changes ($(stat -c %s "$tree/worktree.patch") bytes of patch," \
    "$(tar -tf "$tree/untracked.tar" | wc -l) untracked files), pushed over $before"

  # The images first, one at a time (each a long download and install).
  for label in "${labels[@]}"; do
    ensure_runner "${release_of[$label]}" "${arch_of[$label]}"
    image_of[$label]=$image
  done

  # The containers job's daemon, before its run (one runner).
  if ((containers)); then containers_daemon "${labels[0]}"; fi

  # The runs, PARALLEL at once.
  declare -A started=() label_of=() result=() took=()
  local running=0 done_pid pid status
  for label in "${labels[@]}"; do
    names+=("sb-rehearsal-$$-$label")
    if ((running >= PARALLEL)); then
      status=0
      wait -n -p done_pid || status=$?
      finished "$done_pid" "$status"
      running=$((running - 1))
    fi
    echo "ci-rehearsal: $label: started, log $out/$log_prefix$label.log"
    run_one "$label" >"$out/$log_prefix$label.log" 2>&1 &
    started[$!]=$SECONDS
    label_of[$!]=$label
    running=$((running + 1))
  done
  for pid in "${!label_of[@]}"; do
    [[ -n ${result[${label_of[$pid]}]+x} ]] || finished "$pid"
  done

  # A failed runner is the verdict; one that could not run, with none
  # failed, is none (2).
  local failed=0 unrun=0
  echo
  echo "ci-rehearsal: $rev, job $job"
  for label in "${labels[@]}"; do
    status=${result[$label]}
    printf '  %-18s %-17s %4d min  %s\n' "$label" "$(verdict "$status")" "$((took[$label] / 60))" "$out/$log_prefix$label.log"
    case $status in
    0) ;;
    2 | 125) unrun=1 ;;
    *) failed=1 ;;
    esac
  done
  if ((failed == 0 && unrun)); then return 2; fi
  return "$failed"
}

main "$@"; exit
