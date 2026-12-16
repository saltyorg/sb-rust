#!/usr/bin/env bash
# scripts/release.sh against a fixture repository: the previous-tag
# rule (stable after stable, rc after either, semver precedence, tags the
# commit doesn't contain and tags that aren't releases left out), the
# notes' exact text, the Discord payload (built by jq, so a subject's
# quotes and backslashes survive; the notes cut at 1800 characters; each
# channel's assets), the stable-release probe's three outcomes (a
# stand-in curl, no network), and the verdict on a workflow's latest run
# (invented runs). check.sh runs it in its release scripts' step.
#
#   scripts/release.test.sh
#
# Its last line is `PASS: ...`.
set -euo pipefail
shopt -s inherit_errexit

script="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/release.sh"
fixture=$(mktemp -d)
responder=""
# shellcheck disable=SC2317 # called by the EXIT trap
cleanup() {
  [[ -z $responder ]] || kill "$responder" 2>/dev/null || true
  rm -rf "$fixture"
}
trap cleanup EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# The fixture's git ignores the user's and the system's configuration (no
# signing, no hooks) and the per-user ignore and attributes files (their
# place, under XDG_CONFIG_HOME, a directory that doesn't exist), with a
# fixed identity and clock.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 XDG_CONFIG_HOME="$fixture/no-xdg-config"
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
clock=1700000000
commit() {
  clock=$((clock + 60))
  GIT_AUTHOR_DATE="@$clock +0000" GIT_COMMITTER_DATE="@$clock +0000" \
    git commit --quiet --allow-empty -m "$1"
}
short() { git rev-parse --short "$1"; }

cd "$fixture"
git init --quiet --initial-branch=main
commit "feat: first"
c1=$(short HEAD)
git tag v0.9.0
git tag 01.0.0
commit 'fix: keep "quotes" and a \ backslash'
c2=$(short HEAD)
git tag -a -m "an annotated tag" 1.0.0-rc.1
commit "docs: three"
c3=$(short HEAD)
git tag 1.0.0-rc.2
git tag not-a-release
commit "feat: four"
c4=$(short HEAD)
git tag 1.0.0
git switch --quiet -c side
commit "feat: on a side branch"
git tag 1.0.1-rc.1
git switch --quiet main
commit "fix: six"
c6=$(short HEAD)
git tag 1.0.1-rc.9
commit "fix: seven"
c7=$(short HEAD)
git tag 1.0.1-rc.10
commit "feat: eight"
c8=$(short HEAD)
git tag 1.0.1

repo=saltyorg/sb-rust
notes() { "$script" notes "$1" "$repo"; }

# expect_notes TAG: the notes of TAG are stdin.
expect_notes() {
  local want got
  want=$(cat)
  got=$(notes "$1") || fail "notes $1 failed"
  [[ $got == "$want" ]] || fail "notes $1:"$'\n'"--- want"$'\n'"$want"$'\n'"--- got"$'\n'"$got"
}

# The first release: every commit, and the tag's history as the changelog.
expect_notes 1.0.0-rc.1 <<EOF
## What's Changed

### Commits in this release:

- fix: keep "quotes" and a \\ backslash ($c2)
- feat: first ($c1)

**Full Changelog**: https://github.com/$repo/commits/1.0.0-rc.1
EOF

# An rc after an rc.
expect_notes 1.0.0-rc.2 <<EOF
## What's Changed

### Commits since 1.0.0-rc.1:

- docs: three ($c3)

**Full Changelog**: https://github.com/$repo/compare/1.0.0-rc.1...1.0.0-rc.2
EOF

# The first stable release starts from no stable tag: the rcs, v0.9.0 and
# 01.0.0 (not release tags) don't count.
expect_notes 1.0.0 <<EOF
## What's Changed

### Commits in this release:

- feat: four ($c4)
- docs: three ($c3)
- fix: keep "quotes" and a \\ backslash ($c2)
- feat: first ($c1)

**Full Changelog**: https://github.com/$repo/commits/1.0.0
EOF

# An rc after a stable release; the side branch's 1.0.1-rc.1 isn't in it.
expect_notes 1.0.1-rc.9 <<EOF
## What's Changed

### Commits since 1.0.0:

- fix: six ($c6)

**Full Changelog**: https://github.com/$repo/compare/1.0.0...1.0.1-rc.9
EOF

# Semver precedence: rc.10 follows rc.9.
expect_notes 1.0.1-rc.10 <<EOF
## What's Changed

### Commits since 1.0.1-rc.9:

- fix: seven ($c7)

**Full Changelog**: https://github.com/$repo/compare/1.0.1-rc.9...1.0.1-rc.10
EOF

# A stable release starts from the previous stable one, past its rcs.
expect_notes 1.0.1 <<EOF
## What's Changed

### Commits since 1.0.0:

- feat: eight ($c8)
- fix: seven ($c7)
- fix: six ($c6)

**Full Changelog**: https://github.com/$repo/compare/1.0.0...1.0.1
EOF

# Refused: a tag that isn't a release tag, one the repository hasn't, a
# repository that isn't owner/name, a wrong argument count.
refused() {
  local err
  if err=$("$script" "$@" 2>&1); then fail "accepted: $*"; fi
  [[ $err == release:* ]] || fail "no message for: $*: $err"
}
refused notes v1.0.0 "$repo"
refused notes 01.0.0 "$repo"
refused notes 1.0.0-beta.1 "$repo"
refused notes 9.9.9 "$repo"
refused notes 1.0.0 "not a repo"
refused notes 1.0.0
refused nonsense

# A failed tag listing fails the notes, before any of them: its partial
# output, as an empty one, would read as a first release's. A stand-in
# git first on PATH fails `git tag --merged` and passes the rest on.
mkdir "$fixture/broken-git"
cat >"$fixture/broken-git/git" <<EOF
#!/usr/bin/env bash
if [[ \$1 == tag && \$2 == --merged ]]; then
  echo 1.0.0-rc.2
  echo "fatal: cannot list the tags" >&2
  exit 128
fi
exec $(command -v git) "\$@"
EOF
chmod +x "$fixture/broken-git/git"
for tag in 1.0.1-rc.9 1.0.1; do
  status=0
  out=$(PATH="$fixture/broken-git:$PATH" "$script" notes "$tag" "$repo" 2>"$fixture/broken-git.err") || status=$?
  [[ $status != 0 ]] || fail "notes $tag passed with a failed tag listing:"$'\n'"$out"
  [[ -z $out ]] || fail "notes $tag printed notes with a failed tag listing:"$'\n'"$out"
  grep -q "^release: cannot list the tags merged into $tag" "$fixture/broken-git.err" ||
    fail "notes $tag: no message for the failed tag listing: $(cat "$fixture/broken-git.err")"
done

# A first release with more commits than its notes list: the newest 100,
# a heading that says so, and the changelog link for the rest.
mkdir "$fixture/long"
(
  cd "$fixture/long"
  git init --quiet --initial-branch=main
  for i in $(seq 1 102); do commit "feat: change $i"; done
  git tag 1.0.0
  got=$(notes 1.0.0) || fail "notes of a long first release failed"
  want_head=$'## What\'s Changed\n\n### The newest 100 of this release\'s 102 commits:\n\n'"- feat: change 102 ($(short HEAD))"
  [[ $got == "$want_head"$'\n'* ]] || fail "long first release's head:"$'\n'"$(head -5 <<<"$got")"
  [[ $(grep -c '^- ' <<<"$got") == 100 ]] || fail "long first release lists $(grep -c '^- ' <<<"$got") commits, not 100"
  [[ $(grep '^- ' <<<"$got" | tail -1) == "- feat: change 3 ($(short HEAD~99))" ]] ||
    fail "long first release's last line: $(grep '^- ' <<<"$got" | tail -1)"
  [[ $got == *$'\n\n'"**Full Changelog**: https://github.com/$repo/commits/1.0.0" ]] ||
    fail "long first release's link: $(tail -1 <<<"$got")"
  # At the cap, every commit, under the plain heading.
  git tag 1.0.0-rc.1 HEAD~2
  got=$(notes 1.0.0-rc.1) || fail "notes of a 100-commit first release failed"
  [[ $(grep -c '^- ' <<<"$got") == 100 && $got == *"### Commits in this release:"* ]] ||
    fail "a 100-commit first release:"$'\n'"$(head -5 <<<"$got")"
)

# The Discord payload.
time=2026-11-20T12:00:00.000Z
notes 1.0.1 >"$fixture/stable.md"
payload=$("$script" discord 1.0.1 "$repo" "$fixture/stable.md" "$time") || fail "discord 1.0.1 failed"
releases=https://github.com/$repo/releases
jq -e --rawfile notes "$fixture/stable.md" --arg r "$releases" --arg time "$time" '
  .username == "GitHub"
  and .allowed_mentions == { parse: [] }
  and (.embeds | length) == 1
  and .embeds[0].title == "🚀 New Release: 1.0.1"
  and .embeds[0].description == ($notes | rtrimstr("\n"))
  and .embeds[0].url == "\($r)/tag/1.0.1"
  and .embeds[0].timestamp == $time
  and .embeds[0].color == 5814783
  and .embeds[0].footer.text == "sb-rust"
  and .embeds[0].fields == [
    { name: "📥 Download",
      value: "[sb_linux_amd64](\($r)/download/1.0.1/sb_linux_amd64)\n[sb_linux_arm64](\($r)/download/1.0.1/sb_linux_arm64)",
      inline: true },
    { name: "📝 Full Changelog", value: "[View Changes](\($r)/tag/1.0.1)", inline: true }
  ]' <<<"$payload" >/dev/null || fail "discord 1.0.1 payload: $payload"

# The quotes and the backslash of a subject arrive as text.
notes 1.0.0-rc.1 >"$fixture/rc.md"
payload=$("$script" discord 1.0.0-rc.1 "$repo" "$fixture/rc.md" "$time") || fail "discord 1.0.0-rc.1 failed"
jq -e --arg line "- fix: keep \"quotes\" and a \\ backslash ($c2)" '
  (.embeds[0].description | split("\n") | index($line)) != null
  and (.embeds[0].fields[0].value | test("sb_linux_amd64_beta\\)\n.*sb_linux_arm64_beta\\)$"))' \
  <<<"$payload" >/dev/null || fail "discord 1.0.0-rc.1 payload: $payload"

# Long notes: cut to 1800 characters (not bytes), then "...".
printf 'é%.0s' {1..2000} >"$fixture/long.md"
payload=$("$script" discord 1.0.1 "$repo" "$fixture/long.md" "$time") || fail "discord long failed"
jq -e '.embeds[0].description | length == 1803 and endswith("é...")' <<<"$payload" >/dev/null ||
  fail "long notes not cut to 1800: $(jq '.embeds[0].description | length' <<<"$payload")"
printf 'é%.0s' {1..1800} >"$fixture/edge.md"
payload=$("$script" discord 1.0.1 "$repo" "$fixture/edge.md" "$time") || fail "discord edge failed"
jq -e '.embeds[0].description | length == 1800' <<<"$payload" >/dev/null || fail "1800 characters were cut"

refused discord 1.0.1 "$repo" "$fixture/stable.md" "2026-11-20 12:00"
refused discord 1.0.1 "$repo" "$fixture/missing.md" "$time"
refused discord 1.0.1 "$repo" "$fixture/stable.md"

# Whether a stable release exists, which decides the install-script
# containers' live --repair cases: GitHub's 200 is yes, its 404 no, and
# any other answer (a 502, a rate limit's 403) or none (curl failing)
# fails, so a failed lookup never passes as "not released". A stand-in
# curl first on PATH records its arguments and stdin, answers the
# case's status code and exits with the case's status.
mkdir "$fixture/curl"
cat >"$fixture/curl/curl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$@" >'$fixture/curl/argv'
cat >'$fixture/curl/stdin'
printf %s "\$STUB_CODE"
exit "\$STUB_STATUS"
EOF
chmod +x "$fixture/curl/curl"
# probe CODE STATUS [TOKEN]: release.sh released's stdout, then its status.
probe() {
  local out status=0
  out=$(PATH="$fixture/curl:$PATH" STUB_CODE=$1 STUB_STATUS=$2 GH_TOKEN=${3:-} \
    "$script" released "$repo" 2>"$fixture/curl/stderr") || status=$?
  echo "$out $status"
}
[[ $(probe 200 0 a-token) == "yes 0" ]] || fail "released, 200: $(probe 200 0 a-token)"
grep -Fxq "https://api.github.com/repos/$repo/releases/latest" "$fixture/curl/argv" ||
  fail "released asked another URL: $(cat "$fixture/curl/argv")"
# The token reaches curl on stdin, never in its arguments.
grep -Fxq "Authorization: Bearer a-token" "$fixture/curl/stdin" || fail "released: no token header on stdin"
! grep -Fq a-token "$fixture/curl/argv" || fail "released: the token is in curl's arguments"
[[ $(probe 404 0 a-token) == "no 0" ]] || fail "released, 404: $(probe 404 0 a-token)"
# Without a token (the CI rehearsal's), the request is anonymous.
[[ $(probe 404 0) == "no 0" ]] || fail "released, 404 without a token: $(probe 404 0)"
[[ ! -s $fixture/curl/stdin ]] || fail "released sent a token it doesn't have: $(cat "$fixture/curl/stdin")"
for answer in "502 0" "403 0" "500 0" "000 7" "200 28"; do
  read -r code curl_status <<<"$answer"
  got=$(probe "$code" "$curl_status" a-token)
  [[ $got == " 1" ]] || fail "released, $answer: '$got'"
  grep -q '^release: ' "$fixture/curl/stderr" || fail "released, $answer: no message: $(cat "$fixture/curl/stderr")"
done
refused released "not a repo"
refused released

# The real curl, retrying: a responder on the sandbox's loopback answers
# 503 twice, then 404. Three requests, each with the token, then `no`.
# A stand-in curl first on PATH points GitHub's URL at the responder and
# runs the real curl with release.sh's own options.
cat >"$fixture/responder.py" <<'EOF'
import http.server
import os
import sys

port_file, hits_file, *codes = sys.argv[1:]


class Responder(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        code = int(codes.pop(0) if len(codes) > 1 else codes[0])
        body = b'{"message": "an invented answer"}'
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        with open(hits_file, "a", encoding="utf-8") as hits:
            hits.write(f"{code} {self.headers.get('Authorization')}\n")

    def log_message(self, *_: object) -> None:
        pass


server = http.server.HTTPServer(("127.0.0.1", 0), Responder)
with open(port_file + ".tmp", "w", encoding="utf-8") as port:
    port.write(str(server.server_address[1]))
os.rename(port_file + ".tmp", port_file)
server.serve_forever()
EOF
python3 -I "$fixture/responder.py" "$fixture/port" "$fixture/hits" 503 503 404 &
responder=$!
for _ in $(seq 100); do [[ -s $fixture/port ]] && break; sleep 0.1; done
[[ -s $fixture/port ]] || fail "the local responder didn't start"
mkdir "$fixture/local-curl"
cat >"$fixture/local-curl/curl" <<EOF
#!/usr/bin/env bash
args=()
for arg in "\$@"; do args+=("\${arg/https:\/\/api.github.com/http://127.0.0.1:$(cat "$fixture/port")}"); done
exec $(command -v curl) "\${args[@]}"
EOF
chmod +x "$fixture/local-curl/curl"
status=0
got=$(PATH="$fixture/local-curl:$PATH" GH_TOKEN=a-token "$script" released "$repo" 2>"$fixture/local-curl/stderr") ||
  status=$?
kill "$responder"
wait "$responder" 2>/dev/null || true
responder=""
[[ $got == no && $status == 0 ]] ||
  fail "released over retries: '$got', status $status: $(cat "$fixture/local-curl/stderr")"
[[ $(cat "$fixture/hits") == $'503 Bearer a-token\n503 Bearer a-token\n404 Bearer a-token' ]] ||
  fail "released over retries asked: $(cat "$fixture/hits")"

# Whether a workflow's latest run on the tagged commit passed (the
# release's plan): `release.sh passed WORKFLOW` reads GitHub's listing of
# its runs on stdin. The latest is the one started last; a run still
# queued has no start yet and counts by when it was created, so it is the
# latest and hasn't passed. Invented runs.
run_json() { # STATUS CONCLUSION STARTED CREATED ID: one run's JSON
  local started=null
  [[ $3 == null ]] || started="\"$3\""
  printf '{"id":%s,"status":"%s","conclusion":%s,"run_started_at":%s,"created_at":"%s","html_url":"https://github.com/%s/actions/runs/%s"}' \
    "$5" "$1" "$([[ $2 == null ]] && echo null || echo "\"$2\"")" "$started" "$4" "$repo" "$5"
}
# runs RUN...: a listing of the runs given.
runs() { local IFS=,; printf '{"total_count":%s,"workflow_runs":[%s]}' "$#" "$*"; }
old_pass=$(run_json completed success 2026-11-20T10:00:00Z 2026-11-20T09:59:00Z 11)
new_fail=$(run_json completed failure 2026-11-21T10:00:00Z 2026-11-21T09:59:00Z 12)
queued=$(run_json queued null null 2026-11-22T10:00:00Z 13)
# A re-run moves run_started_at, not created_at: the re-run old one, now
# passing, is the latest.
rerun_pass=$(run_json completed success 2026-11-23T10:00:00Z 2026-11-20T09:59:00Z 11)
latest_passes() { # NAME RUNS: release.sh passed accepts RUNS
  local out
  out=$("$script" passed "$1" <<<"$2" 2>&1) || fail "passed $1 refused:"$'\n'"$out"
  [[ $out == "$1: completed success https://"* ]] || fail "passed $1 printed: $out"
}
latest_refused() { # NAME RUNS PATTERN: release.sh passed refuses RUNS, saying PATTERN
  local out
  if out=$("$script" passed "$1" <<<"$2" 2>&1); then fail "passed $1 accepted:"$'\n'"$2"$'\n'"$out"; fi
  [[ $out == release:*$3* ]] || fail "passed $1: no message with $3: $out"
}
latest_passes ci.yml "$(runs "$old_pass")"
latest_passes conformance.yml "$(runs "$new_fail" "$rerun_pass")"
latest_refused conformance.yml "$(runs "$old_pass" "$queued")" "queued null"
latest_refused conformance.yml "$(runs "$queued" "$old_pass")" "queued null"
latest_refused ci.yml "$(runs "$old_pass" "$new_fail")" "completed failure"
latest_refused ci.yml "$(runs)" "no run"
latest_refused ci.yml '{"message": "Not Found"}' "cannot read"
latest_refused ci.yml 'not json' "cannot read"
refused passed
refused passed a b
# The plan step asks GitHub for ci.yml's runs of the push to main that
# brought the commit, not a pull request's (which tested the commit merged
# into its base), and for every conformance run on it, and gives both to
# `passed`.
workflow=$(dirname -- "$script")/../.github/workflows/release.yml
grep -Fq 'actions/workflows/ci.yml/runs?head_sha=${GITHUB_SHA}&branch=main&event=push&per_page=100' "$workflow" ||
  fail "release.yml's plan doesn't ask for ci.yml's push runs on main"
grep -Fq 'actions/workflows/conformance.yml/runs?head_sha=${GITHUB_SHA}&branch=main&per_page=100' "$workflow" ||
  fail "release.yml's plan doesn't ask for conformance.yml's runs on main"
for w in ci.yml conformance.yml; do
  grep -Eq "scripts/release\.sh passed $w <<<\"\\\$runs\"" "$workflow" || fail "release.yml's plan doesn't judge $w's runs with release.sh passed"
done

echo "PASS: release notes (6 tags, 10 refusals, a failed tag listing, a first release over the 100-commit cap and one at it), the Discord payload (2 channels, the 1800-character cut), the stable-release probe (200, 404, 5 failures, retries through the real curl) and the latest-run verdict (2 passing, 6 refused, the plan step's queries)"
