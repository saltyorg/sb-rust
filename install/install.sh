#!/usr/bin/env bash
{
# The whole script is one brace group, read by bash to its closing brace
# before any of it runs: a download cut short under `curl ... | bash` is a
# syntax error (non-zero), never a partial run that exits 0.
#
# Saltbox installer: downloads, verifies and installs sb, then runs `sb
# setup` (ops spec, "The install script"). It starts from sb-go's
# install.sh, plus `-b <branch>` from the served sb_install.sh:
#
#   curl -sL https://install.saltbox.dev | sudo -H bash && cd /srv/git/saltbox
#   curl -sL https://install.saltbox.dev | sudo -H bash -s -- -b develop -v
#   curl -sL https://install.saltbox.dev | sudo -H bash -s -- --beta
#
# (or `wget -qO-` for `curl -sL`). Nothing here reads stdin, which under
# `curl ... | bash` is the rest of this script; `sb setup` runs attached
# to the terminal, its stdin /dev/null; any failure exits non-zero, so
# `&& cd /srv/git/saltbox` runs only after a complete install.
#
# Copyright the Saltbox contributors; GPL-3.0-only, as sb-go's install.sh.

set -euo pipefail

# The repository sb's releases come from (release spec, "Release
# channels"; sb's self-update uses the same, crates/sb/src/self_update.rs).
# The asset is `sb_linux_amd64`, `_beta` added with --beta; the
# installed sb then follows its own baked channel. arm64 binaries are
# published for later, but this script installs on x86_64 only until
# Saltbox supports arm64 (the maintainer, 2026-11-18).
readonly GITHUB_REPO="saltyorg/sb-rust"
readonly BINARY_NAME="sb"
readonly MIN_BINARY_SIZE=1000000 # 1 MB: a smaller download is an error page
readonly FRESH_INSTALL_UBUNTU_VERSIONS="24.04, 26.04"
readonly RUNTIME_UBUNTU_VERSIONS="22.04, 24.04, 26.04"
readonly DOWNLOAD_ATTEMPTS=3
# A tag is a version (`v1.2.3`, `1.2.3-rc.1`): it goes into a URL and a
# comparison, so nothing else is taken from the release metadata.
readonly TAG_PATTERN='^v?[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$'
# Fixed here, never read from the environment; the policy test, sourcing
# the script, sets them on its own world. STAGED is the binary while it is
# being put in place, removed on exit if it is still there.
INSTALL_PATH="/usr/local/bin/${BINARY_NAME}"
SALTBOX_ROOT="/srv/git/saltbox"
OS_RELEASE_FILE="/etc/os-release"
RETRY_DELAY=2
DOWNLOAD_TOOL=""       # set by check_dependencies
FORCE_DOWNLOAD_TOOL="" # --force-curl / --force-wget
REPAIR_MODE=false
VERBOSE_MODE=false
BETA_MODE=false # --beta: the beta channel's asset, prereleases included
BRANCH="master"
TEMP_DIR=""
STAGED=""
# Network limits: a stalled server ends the try instead of hanging it.
readonly CONNECT_TIMEOUT=10
readonly METADATA_TIMEOUT=30
readonly STALL_SECONDS=60

readonly RED='\033[0;31m'
readonly GREEN='\033[0;32m'
readonly YELLOW='\033[1;33m'
readonly BLUE='\033[0;34m'
readonly NC='\033[0m'

# shellcheck disable=SC2317 # called by the EXIT trap
cleanup() {
  if [[ -n ${TEMP_DIR} && -d ${TEMP_DIR} ]]; then
    rm -rf -- "${TEMP_DIR}"
  fi
  if [[ -n ${STAGED} ]]; then
    rm -f -- "${STAGED}"
  fi
}
trap cleanup EXIT

# The colour codes expanded, the message as given: text from a download
# or a program's output never has its escapes turned into codes.
log_info() { printf '%b[INFO]%b %s\n' "${BLUE}" "${NC}" "$*" >&2; }
log_success() { printf '%b[SUCCESS]%b %s\n' "${GREEN}" "${NC}" "$*" >&2; }
log_warn() { printf '%b[WARN]%b %s\n' "${YELLOW}" "${NC}" "$*" >&2; }
log_error() { printf '%b[ERROR]%b %s\n' "${RED}" "${NC}" "$*" >&2; }
# The installer's own detail lines, shown with -v (sb setup has no
# verbose mode, so -v stays here).
log_detail() {
  if [[ ${VERBOSE_MODE} == true ]]; then
    log_info "$@"
  fi
}

check_privileges() {
  if [[ ${EUID} -ne 0 ]]; then
    log_error "This script must be run as root or with sudo"
    exit 1
  fi
}

# Anything at the Saltbox root, a symlink included, as sb setup's guard.
check_saltbox_exists() {
  if [[ -e ${SALTBOX_ROOT} || -L ${SALTBOX_ROOT} ]]; then
    log_error "${SALTBOX_ROOT} already exists"
    log_error "This installer is for fresh installations only (--repair restores only sb)"
    exit 1
  fi
}

detect_platform() {
  local os arch
  os=$(uname -s | tr '[:upper:]' '[:lower:]')
  arch=$(uname -m)
  if [[ ${os} != linux ]]; then
    log_error "Unsupported operating system: ${os}"
    log_error "This installer only supports Linux"
    exit 1
  fi
  if [[ ${arch} != x86_64 && ${arch} != amd64 ]]; then
    log_error "Unsupported architecture: ${arch}"
    log_error "This installer only supports x86_64/amd64"
    exit 1
  fi
  log_detail "Detected platform: ${os}/${arch}"
}

# The release asset for the channel.
asset_name() {
  if [[ ${BETA_MODE} == true ]]; then
    printf 'sb_linux_amd64_beta\n'
  else
    printf 'sb_linux_amd64\n'
  fi
}

# A value from os-release, read without running the file as shell code.
read_os_release_value() {
  local wanted_key="$1" key="" value=""
  # A last line without a newline is read too.
  while IFS='=' read -r key value || [[ -n ${key} ]]; do
    if [[ ${key} == "${wanted_key}" ]]; then
      value="${value%\"}"
      value="${value#\"}"
      value="${value%\'}"
      value="${value#\'}"
      printf '%s\n' "${value}"
      return 0
    fi
  done <"${OS_RELEASE_FILE}"
  return 1
}

# The release, before any temporary file, download or install.
check_ubuntu_support() {
  local distribution_id="" version_id=""
  if [[ ! -r ${OS_RELEASE_FILE} ]]; then
    log_error "Unable to read ${OS_RELEASE_FILE}"
    log_error "This installer only supports Ubuntu"
    exit 1
  fi
  distribution_id=$(read_os_release_value ID || true)
  version_id=$(read_os_release_value VERSION_ID || true)
  if [[ ${distribution_id} != ubuntu ]]; then
    log_error "Unsupported Linux distribution: ${distribution_id:-unknown}"
    log_error "This installer only supports Ubuntu"
    exit 1
  fi
  if [[ ${REPAIR_MODE} == true ]]; then
    case "${version_id}" in
      22.04 | 24.04 | 26.04) ;;
      *)
        log_error "Unsupported Ubuntu version for repair: ${version_id:-unknown}"
        log_error "Supported repair versions: ${RUNTIME_UBUNTU_VERSIONS}"
        exit 1
        ;;
    esac
  else
    case "${version_id}" in
      24.04 | 26.04) ;;
      *)
        log_error "Unsupported Ubuntu version for fresh installation: ${version_id:-unknown}"
        log_error "Supported fresh-install versions: ${FRESH_INSTALL_UBUNTU_VERSIONS}"
        exit 1
        ;;
    esac
  fi
  log_info "Detected supported Ubuntu version: ${version_id}"
}

# A private directory (mktemp's 0700) for the download.
initialize_temp_dir() {
  TEMP_DIR=$(mktemp -d)
}

check_dependencies() {
  local missing_deps=() cmd
  if [[ -n ${FORCE_DOWNLOAD_TOOL} ]]; then
    if ! command -v "${FORCE_DOWNLOAD_TOOL}" >/dev/null 2>&1; then
      log_error "Forced download tool '${FORCE_DOWNLOAD_TOOL}' is not available"
      exit 1
    fi
    DOWNLOAD_TOOL="${FORCE_DOWNLOAD_TOOL}"
    log_detail "Using forced download tool: ${DOWNLOAD_TOOL}"
  elif command -v curl >/dev/null 2>&1; then
    DOWNLOAD_TOOL=curl
    log_detail "Using curl for downloads"
  elif command -v wget >/dev/null 2>&1; then
    DOWNLOAD_TOOL=wget
    log_detail "Using wget for downloads"
  else
    missing_deps+=("curl or wget")
  fi
  # python3 reads the release JSON; every Ubuntu server release has it
  # (the live-server manifests of 22.04, 24.04 and 26.04 list it).
  for cmd in file mktemp install python3 sha256sum; do
    if ! command -v "${cmd}" >/dev/null 2>&1; then
      missing_deps+=("${cmd}")
    fi
  done
  if [[ ${#missing_deps[@]} -gt 0 ]]; then
    log_error "Missing required dependencies: ${missing_deps[*]}"
    log_error "Please install them and try again"
    exit 1
  fi
  log_detail "All required dependencies are installed"
}

# `url`'s body on stdout, nothing on stdin, within METADATA_TIMEOUT. curl
# takes https only, redirects included (--proto, --proto-redir:
# https://curl.se/docs/manpage.html#--proto-redir). wget's --https-only
# is documented for recursive retrieval only
# (https://www.gnu.org/software/wget/manual/wget.html#Recursive-Accept_002fReject-Options),
# so with wget a redirect's scheme isn't checked; curl is used whenever
# it is there. A failure's cause goes to stderr: wget's -nv keeps it,
# where -q drops it
# (https://www.gnu.org/software/wget/manual/wget.html#Logging-and-Input-File-Options).
fetch() {
  local url="$1"
  if [[ ${DOWNLOAD_TOOL} == curl ]]; then
    curl --proto =https --proto-redir =https -sSfL \
      --connect-timeout "${CONNECT_TIMEOUT}" --max-time "${METADATA_TIMEOUT}" "${url}" </dev/null
  else
    wget --https-only -nv -O- --timeout="${METADATA_TIMEOUT}" --tries=1 "${url}" </dev/null
  fi
}

# The releases in the release JSON on stdin (one release object, or a
# list of them), one line each: its tag and the digest of its asset named
# `$1` (`sha256:<hex>`, or `-` when it has none that is a SHA-256). The
# JSON is parsed by python3's json module, isolated (-I) from the
# environment and the working directory
# (https://docs.python.org/3/using/cmdline.html#cmdoption-I), never
# matched as text, so a tag or digest inside another field is never
# taken; a tag of other characters than a version's (a line break, a
# space) is dropped, so a line is always one release. An answer that
# isn't JSON (an error page) fails, quietly.
releases_from_json() { # asset kind
  python3 -I -c '
import json
import re
import sys

try:
    data = json.load(sys.stdin)
except (ValueError, RecursionError):
    sys.exit(1)
kind = sys.argv[2]
if kind == "object":
    if not isinstance(data, dict):
        sys.exit(1)
    releases = [data]
elif kind == "list":
    releases = data if isinstance(data, list) else [data]
else:
    sys.exit(1)
for release in releases:
    if not isinstance(release, dict):
        continue
    tag = release.get("tag_name")
    if not isinstance(tag, str) or not re.fullmatch(r"[0-9A-Za-z.+-]+", tag):
        continue
    digest = "-"
    assets = release.get("assets")
    for asset in assets if isinstance(assets, list) else []:
        if isinstance(asset, dict) and asset.get("name") == sys.argv[1]:
            found = asset.get("digest")
            if isinstance(found, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", found):
                digest = found
            break
    print(tag, digest)
' "$1" "$2"
}

# The tag and the asset's digest of the release object on stdin, if its
# tag is a version.
release_from_json() {
  local tag digest
  releases_from_json "$(asset_name)" object | while read -r tag digest; do
    if [[ ${tag} =~ ${TAG_PATTERN} ]]; then
      printf '%s %s\n' "${tag}" "${digest}"
    fi
  done
}

# The highest version among the release list's on stdin (--beta:
# prereleases included), with its asset's digest. GNU sort's version
# order puts `~` before anything, even the end of the string, so a
# prerelease's `-` written as `~` sorts below its release, as semver
# orders them
# (https://www.gnu.org/software/coreutils/manual/html_node/Version_002dsort-ordering-rules.html).
# Tags that aren't versions are dropped.
highest_release() {
  local tag digest
  releases_from_json "$(asset_name)" list | while read -r tag digest; do
    if [[ ${tag} =~ ${TAG_PATTERN} ]]; then
      printf '%s %s %s\n' "$(printf '%s' "${tag#v}" | sed 's/-/~/')" "${tag}" "${digest}"
    fi
  done | sort -V -k1,1 | tail -n 1 | cut -d' ' -f2-
}

# The release `pick` (release_from_json or highest_release) finds in
# `url`'s body, as `<tag> <digest>`, or a failure. The body is read whole
# and its fetch's status checked before it is parsed: a transfer that
# breaks after part of the body arrived fails, its partial body dropped
# (a cut-off release list can hold only older tags). A failed fetch
# prints the tool's own error instead (DNS, TLS, a timeout, an HTTP
# status), or its exit status when it gave none, for the caller's
# messages. Its stderr is kept meanwhile in a file in TEMP_DIR, which the
# EXIT trap removes after a Ctrl-C too.
release_from() { # url pick
  local body errors status=0
  errors=$(mktemp -p "${TEMP_DIR:-${TMPDIR:-/tmp}}") || return 1
  body=$(fetch "$1" 2>"${errors}") || status=$?
  if [[ ${status} != 0 ]]; then
    if [[ -s ${errors} ]]; then
      cat -- "${errors}"
    else
      printf '%s exited with status %s\n' "${DOWNLOAD_TOOL}" "${status}"
    fi
    rm -f -- "${errors}"
    return 1
  fi
  rm -f -- "${errors}"
  "$2" <<<"${body}"
}

# The latest release's tag and its asset's SHA-256 digest, from the same
# release JSON, as `<tag> <digest>`: the svm proxy first (cached, no rate
# limit), then GitHub's API when the proxy's fetch fails or gives no tag.
# With --beta, the highest of the release list, prereleases included;
# else GitHub's latest stable release. A release whose asset has no
# SHA-256 digest is refused: its download couldn't be verified.
get_latest_version() {
  local release="" version="" digest="" pick=release_from_json
  local github_api_url="https://api.github.com/repos/${GITHUB_REPO}/releases/latest"
  if [[ ${BETA_MODE} == true ]]; then
    github_api_url="https://api.github.com/repos/${GITHUB_REPO}/releases"
    pick=highest_release
  fi
  local fallback="" proxy_error="" github_error=""
  # A failed fetch's error is shown with -v, and on the final failure.
  if ! release=$(release_from "https://svm.saltbox.dev/version?url=${github_api_url}" "${pick}"); then
    proxy_error=${release}
    release=""
  fi
  # An answer without a usable digest is asked of GitHub too, as no
  # answer is; GitHub's is taken when it has one.
  if [[ -z ${release} || ${release##* } == - ]]; then
    if [[ -z ${release} ]]; then
      log_warn "SVM proxy unavailable, falling back to GitHub API"
    else
      log_warn "SVM proxy's answer has no SHA-256 digest, falling back to GitHub API"
    fi
    if ! fallback=$(release_from "${github_api_url}" "${pick}"); then
      github_error=${fallback}
      fallback=""
    fi
    [[ -z ${fallback} ]] || release="${fallback}"
    if [[ -z ${release} ]]; then
      log_error "Failed to fetch latest release version from both SVM and GitHub API"
      [[ -z ${proxy_error} ]] || log_error "SVM proxy: ${proxy_error}"
      [[ -z ${github_error} ]] || log_error "GitHub API: ${github_error}"
      exit 1
    fi
    [[ -z ${proxy_error} ]] || log_detail "SVM proxy: ${proxy_error}"
  fi
  read -r version digest <<<"${release}"
  if [[ ${digest} == - ]]; then
    log_error "Release ${version} has no SHA-256 digest for $(asset_name)"
    log_error "Its download can't be verified, so it isn't installed"
    [[ -z ${github_error} ]] || log_error "GitHub API: ${github_error}"
    exit 1
  fi
  echo "${version} ${digest}"
}

# The release asset into the temporary directory, from GitHub's releases
# path only (decided.md D-Q2), tried DOWNLOAD_ATTEMPTS times, each try
# ended by a connection that doesn't open or a transfer that stalls; its
# path on stdout.
download_binary() {
  local version="$1"
  local asset
  asset=$(asset_name)
  local download_url="https://github.com/${GITHUB_REPO}/releases/download/${version}/${asset}"
  local temp_binary="${TEMP_DIR}/${BINARY_NAME}"
  local attempt=1
  log_info "Downloading ${BINARY_NAME} version ${version}..."
  log_detail "Download URL: ${download_url}"
  while true; do
    if [[ ${DOWNLOAD_TOOL} == curl ]]; then
      if curl --proto =https --proto-redir =https -fSL --progress-bar \
        --connect-timeout "${CONNECT_TIMEOUT}" --speed-limit 1024 --speed-time "${STALL_SECONDS}" \
        -o "${temp_binary}" "${download_url}" </dev/null; then
        break
      fi
    elif wget --https-only -q --show-progress --tries=1 --connect-timeout="${CONNECT_TIMEOUT}" \
      --read-timeout="${STALL_SECONDS}" -O "${temp_binary}" "${download_url}" </dev/null; then
      break
    fi
    if [[ ${attempt} -ge ${DOWNLOAD_ATTEMPTS} ]]; then
      log_error "Failed to download binary after ${DOWNLOAD_ATTEMPTS} attempts"
      log_error "Download URL was: ${download_url}"
      exit 1
    fi
    log_warn "Download failed, retrying (${attempt}/${DOWNLOAD_ATTEMPTS})..."
    attempt=$((attempt + 1))
    sleep "${RETRY_DELAY}"
  done
  log_success "Download completed"
  echo "${temp_binary}"
}

# The download is of a sane size, its SHA-256 is the release asset's
# digest (checked before anything parses it, makes it executable or runs
# it), it is an x86-64 ELF executable, and its `version` reports the tag
# (without its `v`, as sb's self-update compares) as the first line of
# its stdout and the channel asked for as the second; what it writes to
# stderr (a warning about the host's sb config, say) is shown only when
# the check fails.
verify_binary() {
  local binary_path="$1" expected_version="$2" expected_digest="${3-}"
  local file_size file_type actual_digest version_output channel_output actual_version status=0
  local errors="${TEMP_DIR}/version.stderr"
  log_info "Verifying downloaded binary..."
  if [[ ! -f ${binary_path} ]]; then
    log_error "Binary file not found at ${binary_path}"
    exit 1
  fi
  file_size=$(stat -c%s "${binary_path}")
  if [[ ${file_size} -lt ${MIN_BINARY_SIZE} ]]; then
    log_error "Binary file size (${file_size} bytes) is too small (expected at least ${MIN_BINARY_SIZE} bytes)"
    log_error "This might indicate a corrupted download or HTML error page"
    exit 1
  fi
  log_detail "Binary size: ${file_size} bytes"
  if [[ ! ${expected_digest} =~ ^sha256:[0-9a-f]{64}$ ]]; then
    log_error "No SHA-256 digest to check the download against"
    exit 1
  fi
  # The digest is compared as text, not with `sha256sum --check`, which
  # reads a list of `<hash>  <file name>` lines: the digest comes from the
  # release JSON, not a checksum file, and both values go in the message.
  actual_digest=$(sha256sum <"${binary_path}")
  actual_digest="sha256:${actual_digest%% *}"
  if [[ ${actual_digest} != "${expected_digest}" ]]; then
    log_error "SHA-256 mismatch!"
    log_error "Release asset's digest: ${expected_digest}"
    log_error "Downloaded file's:      ${actual_digest}"
    exit 1
  fi
  log_detail "SHA-256: ${actual_digest}"
  file_type=$(file -b "${binary_path}")
  if [[ ! ${file_type} =~ ELF\ 64-bit.*executable.*x86-64 ]]; then
    log_error "Downloaded file is not a valid Linux executable"
    log_error "File type: ${file_type}"
    exit 1
  fi
  log_detail "File type: ${file_type}"
  chmod 0755 "${binary_path}"
  log_detail "Testing binary execution..."
  version_output=$("${binary_path}" version 2>"${errors}" </dev/null) || status=$?
  if [[ ${status} -ne 0 ]]; then
    log_error "Binary failed to execute (exit ${status})"
    if [[ ${status} -eq 126 ]]; then
      log_error "It can't be run from ${TEMP_DIR%/*}: is it mounted noexec?"
    fi
    log_error "Output: ${version_output} $(cat -- "${errors}")"
    exit 1
  fi
  # The second line names the binary's release channel.
  channel_output=$(printf '%s\n' "${version_output}" | sed -n 2p)
  version_output="${version_output%%$'\n'*}"
  log_detail "Version output: ${version_output}"
  # `Saltbox CLI version: X.Y.Z (commit: abc1234)`, sb's and sb-go's line.
  if [[ ! ${version_output} =~ ^Saltbox\ CLI\ version:\ ([^ ]+)\ \(commit:\ .+\)$ ]]; then
    log_error "Version output format is incorrect!"
    log_error "Expected format: 'Saltbox CLI version: X.X.X (commit: xxxxx)'"
    log_error "Got: ${version_output} $(cat -- "${errors}")"
    exit 1
  fi
  actual_version="${BASH_REMATCH[1]}"
  if [[ ${actual_version} != "${expected_version#v}" && ${actual_version} != "${expected_version}" ]]; then
    log_error "Version mismatch!"
    log_error "Expected version: ${expected_version}"
    log_error "Binary reports version: ${actual_version}"
    exit 1
  fi
  # The channel asked for (release, or beta with --beta): a mislabelled
  # asset would set the host's channel, which it then follows.
  local channel=release
  [[ ${BETA_MODE} == true ]] && channel=beta
  if [[ ${channel_output} != "Release channel: ${channel}" ]]; then
    log_error "Channel mismatch!"
    log_error "Expected: Release channel: ${channel}"
    log_error "Binary reports: ${channel_output}"
    exit 1
  fi
  log_success "Binary verification passed (version: ${actual_version}, channel: ${channel})"
}

# Whether version `$1` sorts below `$2`, prereleases below their release
# (`-` sorts as `~`, as highest_release orders them).
version_lower() {
  local a b
  a=$(printf '%s' "$1" | sed 's/-/~/')
  b=$(printf '%s' "$2" | sed 's/-/~/')
  [[ ${a} != "${b}" && $(printf '%s\n%s\n' "${a}" "${b}" | sort -V | head -n 1) == "${a}" ]]
}

# --repair puts sb back at the release found, never at one older than the
# installed sb says it is: a proxy answering with an older genuine
# release can't roll a host back. Going from a prerelease to the release
# channel (no --beta) may install a lower version, as `sb self-update
# --channel release` may. An installed sb that doesn't run or doesn't
# say its version (a broken one, the reason to repair) isn't compared.
refuse_older_than_installed() {
  local new="${1#v}" output installed prerelease
  [[ -x ${INSTALL_PATH} ]] || return 0
  output=$("${INSTALL_PATH}" version </dev/null 2>/dev/null) || return 0
  output="${output%%$'\n'*}"
  [[ ${output} =~ ^Saltbox\ CLI\ version:\ v?([0-9]+\.[0-9]+\.[0-9]+)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?\ \(commit:\ .+\)$ ]] \
    || return 0
  installed="${BASH_REMATCH[1]}${BASH_REMATCH[2]}${BASH_REMATCH[3]}"
  prerelease="${BASH_REMATCH[2]}"
  log_detail "Installed version: ${installed}"
  version_lower "${new}" "${installed}" || return 0
  if [[ ${BETA_MODE} != true && -n ${prerelease} ]]; then
    log_warn "Installing ${new} over the prerelease ${installed}: the release channel"
    return 0
  fi
  log_error "Release ${new} is older than the installed sb ${installed}"
  log_error "--repair never installs an older release"
  exit 1
}

# The binary into INSTALL_PATH, root's and 0755, by a rename in its
# directory (never into a directory at that path: `mv -T`), synced: a
# running sb is never written over, and no half-copied file is ever at
# the path. It is staged under a name mktemp makes, never a predictable
# one something could already be at. An interrupted run leaves no staged
# file (cleanup).
install_binary() {
  local binary_path="$1"
  if ! STAGED=$(mktemp "${INSTALL_PATH}.install.XXXXXX"); then
    log_error "Failed to create a staging file beside ${INSTALL_PATH}"
    exit 1
  fi
  log_info "Installing binary to ${INSTALL_PATH}..."
  if [[ -e ${INSTALL_PATH} ]]; then
    log_warn "Existing binary found at ${INSTALL_PATH}, replacing it..."
  fi
  if ! install -m 0755 -o root -g root "${binary_path}" "${STAGED}"; then
    log_error "Failed to copy binary to ${INSTALL_PATH}"
    exit 1
  fi
  if ! mv -fT -- "${STAGED}" "${INSTALL_PATH}"; then
    log_error "Failed to move binary into place at ${INSTALL_PATH}"
    exit 1
  fi
  STAGED=""
  sync -- "${INSTALL_PATH}" "${INSTALL_PATH%/*}" || true
  log_success "Binary installed successfully"
}

# `sb setup -b <branch>`, the branch one argument, attached to the
# terminal (never captured, so sb draws its own progress and errors),
# stdin /dev/null so it can never read the piped script. sb's exit code
# is the installer's.
run_setup() {
  local status=0
  log_info "Running setup command..."
  echo "" >&2
  "${INSTALL_PATH}" setup -b "${BRANCH}" </dev/null || status=$?
  if [[ ${status} -ne 0 ]]; then
    log_error "Setup command failed"
    exit "${status}"
  fi
  echo "" >&2
  log_success "Setup completed successfully"
}

usage() {
  cat <<EOF
Usage: $0 [OPTIONS]

Options:
  -b <branch>        Saltbox branch to install (default: master)
  -v, --verbose      Show the installer's own detail lines
  --force-curl       Force using curl for downloads
  --force-wget       Force using wget for downloads
  --repair           Restore only the sb binary on an existing installation
  --beta             Install the beta channel (prereleases included)
  -h, --help         Show this help message
EOF
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case $1 in
      -b)
        # A value starting with `-` is a forgotten branch before another
        # option, refused before anything is downloaded.
        if [[ $# -lt 2 || -z $2 || $2 == -* ]]; then
          log_error "-b needs a branch name"
          exit 1
        fi
        BRANCH="$2"
        shift 2
        ;;
      -v | --verbose)
        VERBOSE_MODE=true
        shift
        ;;
      --force-curl)
        FORCE_DOWNLOAD_TOOL=curl
        shift
        ;;
      --force-wget)
        FORCE_DOWNLOAD_TOOL=wget
        shift
        ;;
      --repair)
        REPAIR_MODE=true
        shift
        ;;
      --beta)
        BETA_MODE=true
        shift
        ;;
      -h | --help)
        usage
        exit 0
        ;;
      *)
        log_error "Unknown option: $1"
        echo "Use -h or --help for usage information" >&2
        exit 1
        ;;
    esac
  done
}

main() {
  local release version digest temp_binary
  log_info "Saltbox CLI Installer"
  check_privileges
  if [[ ${REPAIR_MODE} != true ]]; then
    check_saltbox_exists
  fi
  detect_platform
  check_ubuntu_support
  check_dependencies
  initialize_temp_dir
  log_info "Fetching latest release information..."
  release=$(get_latest_version)
  read -r version digest <<<"${release}"
  log_info "Latest version: ${version}"
  if [[ ${REPAIR_MODE} == true ]]; then
    refuse_older_than_installed "${version}"
  fi
  temp_binary=$(download_binary "${version}")
  verify_binary "${temp_binary}" "${version}" "${digest}"
  install_binary "${temp_binary}"
  if [[ ${REPAIR_MODE} == true ]]; then
    log_success "Saltbox CLI repair complete!"
    log_info "Installed ${BINARY_NAME} to ${INSTALL_PATH} with mode 0755"
    return
  fi
  run_setup
  log_success "Installation complete!"
  log_info "You can now use the '${BINARY_NAME}' command"
}

# Run unless sourced (the policy test sources the functions): `return`
# works at the top level only in a sourced file, never under `bash -s`,
# a pipe or `bash install.sh`, and no environment variable can turn the
# run off. Under `curl ... | bash`, BASH_SOURCE[0] isn't $0, so that
# can't decide it.
if ! (return 0 2>/dev/null); then
  parse_args "$@"
  main
fi

}
