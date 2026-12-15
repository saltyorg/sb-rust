#!/usr/bin/env bash
# The release workflow's shell logic (release spec, "Release notes and
# announcement"): a release's notes and its Discord announcement, in the
# form sb-go's build.yml gives them (its "Generate Release Notes" and
# "Notify Discord" steps).
# scripts/release.test.sh tests it.
#
#   scripts/release.sh notes TAG REPOSITORY
#       The notes in Markdown, on stdout, from the git repository in the
#       current directory, which must have TAG and the earlier tags.
#   scripts/release.sh discord TAG REPOSITORY NOTES_FILE TIMESTAMP
#       The Discord webhook's JSON payload, on stdout.
#   scripts/release.sh released REPOSITORY
#       `yes` when REPOSITORY has a stable release, `no` when GitHub says
#       it has none; anything else fails. GH_TOKEN, if set, authenticates.
#   scripts/release.sh passed WORKFLOW
#       Reads GitHub's listing of WORKFLOW's runs on stdin; prints the
#       latest run's status, conclusion and URL, and fails unless it
#       completed with success.
#
# TAG is a release tag (`1.0.0`, `1.0.0-rc.1`), REPOSITORY `owner/name`
# (GITHUB_REPOSITORY), TIMESTAMP UTC (`2026-11-20T12:00:00.000Z`).
set -euo pipefail
shopt -s inherit_errexit

# Semver without leading zeros, as the release workflow's plan job reads it.
n='(0|[1-9][0-9]*)'
release_re="^$n\\.$n\\.$n(-rc\\.$n)?\$"
stable_re="^$n\\.$n\\.$n\$"

# Discord's embed description takes up to 4096 characters:
# https://discord.com/developers/docs/resources/message#embed-object-embed-limits
# The notes are cut at sb-go's 1800, which leaves the embed short.
description_max=1800

# A first release lists only its newest commits: its range is the whole
# history (over 900 commits when the cap was set), and GitHub refuses a
# release body over 125,000 characters (UNVERIFIED: not in the REST
# reference; it is the figure of GitHub's own "body is too long" error).
# At 100 lines the body stays under it while the subjects average under
# 1,200 characters; the changelog link after them holds the rest.
first_release_max=100

die() {
  echo "release: $*" >&2
  exit 1
}

usage() {
  die "usage: release.sh notes TAG REPOSITORY | discord TAG REPOSITORY NOTES_FILE TIMESTAMP | released REPOSITORY | passed WORKFLOW"
}

check_args() {
  local tag=$1 repo=$2
  [[ $tag =~ $release_re ]] || die "not a release tag: $tag"
  [[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "not owner/name: $repo"
}

# previous_tag TAG: the release tag the notes start from, or nothing for the
# first release. For a stable TAG, the previous stable tag; for an rc, the
# previous tag of either kind. Previous: the highest by semver precedence of
# the tags below TAG that its commit contains, so a tag on a branch that
# TAG's commit doesn't contain is never one.
previous_tag() {
  local tag=$1 pattern=$release_re commit
  if [[ $tag =~ $stable_re ]]; then pattern=$stable_re; fi
  commit=$(git rev-parse --verify --quiet "refs/tags/$tag^{commit}") || die "no tag $tag in this repository"
  # Listed whole, its status checked, then split: a failed listing (its
  # partial output, or none, would read as a first release) fails the
  # notes before any of them. `mapfile < <(...)` never sees the status.
  local merged
  merged=$(git tag --merged "$commit") || die "cannot list the tags merged into $tag"
  local -a tags
  mapfile -t tags <<<"$merged"
  local -a candidates=()
  local t
  for t in "${tags[@]}"; do
    if [[ $t =~ $pattern && $t != "$tag" ]]; then candidates+=("$t"); fi
  done
  # Ranked as install.sh ranks: `-` becomes `~`, which GNU sort orders before
  # the release it precedes (1.0.0~rc.9 < 1.0.0~rc.10 < 1.0.0).
  # https://www.gnu.org/software/coreutils/manual/html_node/Version_002dsort-ordering-rules.html
  printf '%s\n' "${candidates[@]}" "$tag" | tr '-' '~' | sort -V | tr '~' '-' |
    awk -v tag="$tag" '!done && $0 == tag { print prev; done = 1 } !done && NF { prev = $0 }'
}

notes() {
  (($# == 2)) || usage
  local tag=$1 repo=$2 previous range count limit=()
  check_args "$tag" "$repo"
  previous=$(previous_tag "$tag")
  range="refs/tags/$tag"
  echo "## What's Changed"
  echo
  if [[ -n $previous ]]; then
    echo "### Commits since $previous:"
    range="refs/tags/$previous..refs/tags/$tag"
  else
    count=$(git rev-list --count "$range")
    if ((count > first_release_max)); then
      echo "### The newest $first_release_max of this release's $count commits:"
      limit=(--max-count="$first_release_max")
    else
      echo "### Commits in this release:"
    fi
  fi
  echo
  git -c log.showSignature=false log --no-decorate --pretty=tformat:'- %s (%h)' "${limit[@]}" "$range"
  echo
  if [[ -n $previous ]]; then
    echo "**Full Changelog**: https://github.com/$repo/compare/$previous...$tag"
  else
    # No compare view without a base: GitHub's own notes link the tag's
    # history for a first release.
    echo "**Full Changelog**: https://github.com/$repo/commits/$tag"
  fi
}

discord() {
  (($# == 4)) || usage
  local tag=$1 repo=$2 notes_file=$3 timestamp=$4 suffix=_beta
  check_args "$tag" "$repo"
  [[ -f $notes_file ]] || die "no notes file: $notes_file"
  [[ $timestamp =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{3})?Z$ ]] ||
    die "not a UTC timestamp: $timestamp"
  # The assets of the release's own channel: a stable release's plain
  # ones, a prerelease's `_beta` ones (release spec, "Release channels").
  if [[ $tag =~ $stable_re ]]; then suffix=; fi
  # Every value goes in as a jq argument, so quotes, backslashes and
  # newlines in commit subjects reach Discord as text:
  # https://jqlang.org/manual/v1.6/#invoking-jq
  jq -n --rawfile notes "$notes_file" --arg tag "$tag" --arg repo "$repo" \
    --arg timestamp "$timestamp" --arg suffix "$suffix" --argjson max "$description_max" '
    "https://github.com/\($repo)/releases" as $releases
    | ($notes | sub("\n+$"; "")) as $text
    | {
        username: "GitHub",
        allowed_mentions: { parse: [] },
        avatar_url: "https://github.githubassets.com/images/modules/logos_page/GitHub-Mark.png",
        embeds: [{
          title: "🚀 New Release: \($tag)",
          description: (if ($text | length) > $max then $text[:$max] + "..." else $text end),
          color: 5814783,
          url: "\($releases)/tag/\($tag)",
          timestamp: $timestamp,
          footer: { text: "sb-rust", icon_url: "https://github.com/saltyorg.png" },
          fields: [
            {
              name: "📥 Download",
              value: (["amd64", "arm64"]
                | map("sb_linux_\(.)\($suffix)" | "[\(.)](\($releases)/download/\($tag)/\(.))")
                | join("\n")),
              inline: true
            },
            {
              name: "📝 Full Changelog",
              value: "[View Changes](\($releases)/tag/\($tag))",
              inline: true
            }
          ]
        }]
      }'
}

# released REPOSITORY: whether REPOSITORY has a latest (stable) release,
# which decides the install-script containers' live --repair cases
# (release spec, CI). GitHub answers 200 with it and 404 without one
# (https://docs.github.com/en/rest/releases/releases#get-the-latest-release);
# any other answer, after curl's retries of a transient one (408, 429,
# 5xx: https://curl.se/docs/manpage.html#--retry), or none fails, so a
# failed lookup never reads as "not released". The body goes to a
# temporary file, not /dev/null: curl truncates its output file before a
# retry, which /dev/null refuses (curl exits 23 after one request,
# 7.81.0 and 8.5.0). curl, not gh: gh has no
# anonymous mode, and the CI rehearsal has no token. The token goes in
# as a header read from stdin (https://curl.se/docs/manpage.html#-H), so
# it never shows in the process list.
released() {
  (($# == 1)) || usage
  local repo=$1 code
  [[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "not owner/name: $repo"
  local url="https://api.github.com/repos/$repo/releases/latest"
  released_body=$(mktemp) || die "cannot make a temporary file"
  trap 'rm -f -- "$released_body"' EXIT
  local -a curl=(curl --silent --show-error --output "$released_body" --write-out '%{http_code}'
    --retry 3 --connect-timeout 10 --max-time 60
    --header "Accept: application/vnd.github+json" --header "X-GitHub-Api-Version: 2022-11-28")
  if [[ -n ${GH_TOKEN:-} ]]; then
    code=$(printf 'Authorization: Bearer %s\n' "$GH_TOKEN" | "${curl[@]}" --header @- "$url") ||
      die "cannot ask GitHub whether $repo has a stable release"
  else
    code=$("${curl[@]}" "$url" </dev/null) || die "cannot ask GitHub whether $repo has a stable release"
  fi
  case $code in
  200) echo yes ;;
  404) echo no ;;
  *) die "GitHub answered HTTP $code when asked whether $repo has a stable release" ;;
  esac
}

# passed WORKFLOW: whether the latest of WORKFLOW's runs, as GitHub lists
# them on stdin ("List workflow runs for a workflow":
# https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-workflow),
# completed with success. The latest is the run started last:
# run_started_at moves on a re-run, created_at doesn't. A run still
# queued has no start yet, so it counts by its creation: it is newer than
# the runs before it and hasn't passed. The listing's order isn't
# documented, so it is not relied on. A listing that isn't one (an error's
# JSON, no JSON) fails, as does one without runs.
passed() {
  (($# == 1)) || usage
  local workflow=$1 runs latest
  runs=$(cat)
  latest=$(jq -r '(.workflow_runs // error("no workflow_runs"))
    | max_by(.run_started_at // .created_at) // empty
    | "\(.status) \(.conclusion) \(.html_url)"' <<<"$runs" 2>/dev/null) ||
    die "cannot read $workflow's runs: ${runs:0:200}"
  [[ $latest == "completed success "* ]] || die "$workflow's latest run hasn't passed: ${latest:-no run}"
  echo "$workflow: $latest"
}

(($# >= 1)) || usage
command=$1
shift
case $command in
notes) notes "$@" ;;
discord) discord "$@" ;;
released) released "$@" ;;
passed) passed "$@" ;;
*) usage ;;
esac
