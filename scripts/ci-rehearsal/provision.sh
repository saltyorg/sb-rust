#!/usr/bin/env bash
# Provisions a CI rehearsal's root filesystem, as root inside it, the way
# GitHub's Ubuntu runner images are built for what ci.yml's task job
# relies on (scripts/ci-rehearsal.sh). Each part names the runner-images
# build script it follows:
# https://github.com/actions/runner-images/tree/main/images/ubuntu/scripts/build
# - the apt packages of the image's toolset (install-apt-vital.sh,
#   install-apt-common.sh): toolset-<release>[-arm64].json's vital,
#   common and cmd packages, read from runner-images' main branch when
#   the rehearsal image is built;
# - git from the git-core PPA, with `safe.directory = *` in
#   /etc/gitconfig (install-git.sh);
# - python3 with pip and venv (install-python.sh);
# - rustup's stable toolchain, minimal profile, with rustfmt and clippy,
#   in /etc/skel (install-rust.sh), so the runner user's home has it; the
#   image runs sh.rustup.rs's script, which downloads rustup-init: here
#   rustup-init itself, at a pinned release;
# - /opt/hostedtoolcache, and /opt and /usr/share open to everyone
#   (configure-environment.sh, configure-system.sh);
# - the runner user, uid 1001, with passwordless sudo, its home 0750.
# Not installed: the image's other toolchains (Docker, .NET, Java,
# browsers, ...), which the task job doesn't use, and its toolcache's
# preinstalled Node and Python: the setup actions download the same
# builds (actions/node-versions, python-versions).
# Besides the image: Node 24 for running the job's JavaScript actions (the
# runner's own `externals`), and python3-yaml for the job runner (job.py).
#
# What it runs as root is pinned: rustup-init and Node each at a release
# whose SHA-256 for each architecture is written here (RUSTUP_VERSION,
# NODE_VERSION; moved by hand, each with its digests). The toolset's lists
# follow runner-images' main branch, so a rebuild follows GitHub's images
# (CONSTRAINTS.md, "Images the gate keeps"); what they list reaches apt
# only as a package name.
#
# Usage: provision.sh RELEASE ARCH   (22.04|24.04|26.04, amd64|arm64)
set -euo pipefail

# rustup-init 1.29.3, each build's SHA-256 as rustup publishes it beside
# the build (`rustup-init.sha256`):
# https://rust-lang.github.io/rustup/installation/other.html
RUSTUP_VERSION=1.29.3
RUSTUP_SHA256_AMD64=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
RUSTUP_SHA256_ARM64=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
# Node 24.24.0, each archive's SHA-256 from the release's SHASUMS256.txt,
# whose signature was checked against nodejs/release-keys when it was
# pinned: https://github.com/nodejs/node#verifying-binaries
NODE_VERSION=24.24.0
NODE_SHA256_AMD64=e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17
NODE_SHA256_ARM64=1d72b6c0f94bed300f455af7a57c373b1b899cf6768c51176b336a200db5de31

# download URL FILE: over HTTPS only, redirects included, given up after
# five minutes, a failure tried again.
# https://curl.se/docs/manpage.html#--proto
download() {
  curl -fsSL --proto =https --proto-redir =https --connect-timeout 30 --max-time 300 --retry 3 -o "$2" "$1"
}

# checked FILE SHA256: FILE's SHA-256 is SHA256, or provisioning stops.
checked() {
  [[ $2 =~ ^[0-9a-f]{64}$ ]] || { echo "provision: no SHA-256 pinned for $1" >&2; exit 1; }
  printf '%s  %s\n' "$2" "$1" | sha256sum --check --strict -
}

# package_name NAME: whether NAME is a Debian package name (Debian
# Policy, 5.6.1: lower-case letters, digits, `+`, `-` and `.`, two
# characters at least, starting with a letter or a digit), so that no
# toolset entry reaches apt as an option.
# https://www.debian.org/doc/debian-policy/ch-controlfields.html#source
package_name() {
  [[ $1 =~ ^[a-z0-9][a-z0-9+.-]+$ ]]
}

# Sourced (test_job.py's tests): the definitions above only.
[[ ${BASH_SOURCE[0]} == "$0" ]] || return 0

release=${1:?usage: provision.sh RELEASE ARCH}
arch=${2:?usage: provision.sh RELEASE ARCH}
case $arch in
amd64)
  suffix='' node_arch=x64 node_sha256=$NODE_SHA256_AMD64
  rustup_target=x86_64-unknown-linux-gnu rustup_sha256=$RUSTUP_SHA256_AMD64
  ;;
arm64)
  suffix=-arm64 node_arch=arm64 node_sha256=$NODE_SHA256_ARM64
  rustup_target=aarch64-unknown-linux-gnu rustup_sha256=$RUSTUP_SHA256_ARM64
  ;;
*) echo "provision: unknown architecture $arch" >&2; exit 2 ;;
esac
export DEBIAN_FRONTEND=noninteractive

# A download that fails is tried again, as the images' own apt wrapper
# tries it again (configure-apt-mock.sh).
printf 'Acquire::Retries "10";\n' >/etc/apt/apt.conf.d/80-rehearsal-retries
apt-get update
apt-get install -y --no-install-recommends ca-certificates curl jq gnupg software-properties-common

work=$(mktemp -d)
download "https://raw.githubusercontent.com/actions/runner-images/main/images/ubuntu/toolsets/toolset-${release//./}${suffix}.json" \
  "$work/toolset.json"
# A list gone from the toolset fails here (jq can't iterate null), not
# as an image with fewer packages.
names=$(jq -r '.apt.vital_packages[], .apt.common_packages[], .apt.cmd_packages[]' "$work/toolset.json")
mapfile -t listed <<<"$names"
# A name with no installation candidate (24.04's `netcat`, a virtual
# package with two providers) is left out, and said. An entry that isn't
# a package name stops provisioning; `--` ends apt's options all the same.
packages=()
for p in "${listed[@]}"; do
  package_name "$p" || { echo "provision: not a package name in the toolset: '$p'" >&2; exit 1; }
  candidate=$(apt-cache policy -- "$p" | awk '/Candidate:/ { print $2 }')
  if [[ -n $candidate && $candidate != '(none)' ]]; then
    packages+=("$p")
  else
    echo "provision: $p has no installation candidate here, left out"
  fi
done
apt-get install -y --no-install-recommends -- "${packages[@]}"

add-apt-repository -y ppa:git-core/ppa
apt-get update
apt-get install -y --no-install-recommends git
add-apt-repository -y --remove ppa:git-core/ppa
printf '[safe]\n        directory = *\n' >>/etc/gitconfig

apt-get install -y --no-install-recommends python3 python3-dev python3-pip python3-venv python3-yaml
apt-get clean
rm -rf /var/lib/apt/lists/*

export RUSTUP_HOME=/etc/skel/.rustup CARGO_HOME=/etc/skel/.cargo
download "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$rustup_target/rustup-init" "$work/rustup-init"
checked "$work/rustup-init" "$rustup_sha256"
chmod +x "$work/rustup-init"
"$work/rustup-init" -y --default-toolchain=stable --profile=minimal
"$CARGO_HOME/bin/rustup" component add rustfmt clippy
rm -rf "${CARGO_HOME:?}"/registry/*

mkdir -p /opt/hostedtoolcache
chmod -R 777 /opt /usr/share

# The runner user (GitHub's runners: uid 1001, in adm and users), its
# home 0750, as useradd makes it on Ubuntu (HOME_MODE in login.defs) and
# as the hosted runners have it.
useradd --create-home --uid 1001 --shell /bin/bash --groups adm,users runner
chmod 0750 /home/runner
printf 'runner ALL=(ALL) NOPASSWD:ALL\n' >/etc/sudoers.d/runner
chmod 0440 /etc/sudoers.d/runner

# Node 24, the runner's own for `using: node24` actions, at the pinned
# release, checked against its pinned SHA-256.
node_dir=/opt/runner-externals/node24
file=node-v$NODE_VERSION-linux-$node_arch.tar.xz
download "https://nodejs.org/dist/v$NODE_VERSION/$file" "$work/$file"
checked "$work/$file" "$node_sha256"
mkdir -p "$node_dir"
tar -xJf "$work/$file" -C "$node_dir" --strip-components=1
rm -rf "$work"
"$node_dir/bin/node" --version
