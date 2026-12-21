"""Shared fixtures, stubs, and helpers for scripts/tests/ (ADR-041)."""

from __future__ import annotations

import os
import re
import shutil
import subprocess  # nosec B404 # test harness invokes git, bash, and scripts under test
import sys
import tempfile
import threading
import unittest
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = SCRIPTS_DIR.parent
GUARD_SCRIPT = SCRIPTS_DIR / "floor-guard.py"

REPORTED_RULES = frozenset(
    {
        "assertion-removed",
        "test-removed",
        "test-deleted",
        "gate-line-removed",
        "skip-added",
    }
)

# Clean base environment: strip caller GIT_* variables, FLOOR_APPROVED,
# SB_TEST_ROOT, and SB_GATE_MUTATION so scratch repos stay hermetic.
SCRATCH_BASE_ENV: dict[str, str] = {
    k: v
    for k, v in os.environ.items()
    if not k.startswith("GIT_")
    and k not in {"FLOOR_APPROVED", "SB_TEST_ROOT", "SB_GATE_MUTATION"}
}
SCRATCH_BASE_ENV["GIT_CONFIG_GLOBAL"] = "/dev/null"
SCRATCH_BASE_ENV["GIT_CONFIG_SYSTEM"] = "/dev/null"


def _which(tool: str) -> str:
    found = shutil.which(tool)
    if not found:
        raise RuntimeError(f"required system tool not found on PATH: {tool}")
    return found


SYSTEM_TOOLS = (
    "awk",
    "basename",
    "bash",
    "cat",
    "chmod",
    "curl",
    "dirname",
    "env",
    "file",
    "find",
    "getconf",
    "git",
    "grep",
    "id",
    "mkdir",
    "ip",
    "mktemp",
    "mount",
    "rm",
    "sed",
    "setsid",
    "sha256sum",
    "sleep",
    "sort",
    "stat",
    "tar",
    "truncate",
    "unshare",
    "xargs",
)
SYSTEM_TOOL_PATHS: dict[str, str] = {t: _which(t) for t in SYSTEM_TOOLS}
REAL_NPROC = _which("nproc")
REAL_TIMEOUT = _which("timeout")


@dataclass(frozen=True)
class GuardResult:
    status: int
    found: list[str]
    reported: list[str]
    approved: list[str]
    output: str


@dataclass(frozen=True)
class ToolCall:
    tool: str
    target: str
    args: str
    build_target: str
    cov_target: str


@dataclass(frozen=True)
class CheckResult:
    status: int
    output: str
    calls: list[ToolCall]
    root: str
    gitleaks_input: str | None
    changes_diff: str | None
    cross_opts: str | None
    nextest_env: str | None
    root_tests: str | None
    binary_runs: str | None
    rehearsal_shared: str | None
    rehearsal_fits: str | None


def _write_tree(
    root: Path, entries: Mapping[str, str | None], *, mode: int | None = None
) -> None:
    for rel, text in entries.items():
        target = root / rel
        if text is None:
            if target.exists() or target.is_symlink():
                target.unlink()
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
        if mode is not None:
            target.chmod(mode)


def _git(cwd: Path, env: dict[str, str], *args: str) -> str:
    proc = subprocess.run(  # nosec B603 B607 # fixed git executable in scratch repo
        ["git", *args],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    )
    return proc.stdout


def run_guard(
    base: Mapping[str, str],
    change: Mapping[str, str | None] | Sequence[Mapping[str, str | None]],
    *,
    commit: bool = False,
    config: Mapping[str, str] | None = None,
    message: str = "test",
    base_message: str = "test",
    approved: str | None = None,
) -> GuardResult:
    """Run scripts/floor-guard.py against `change` on top of committed `base`."""
    with tempfile.TemporaryDirectory(prefix="floor-guard-") as tmp:
        root = Path(tmp)
        scratch = {**SCRATCH_BASE_ENV, "HOME": tmp, "XDG_CONFIG_HOME": tmp}

        def save(msg: str = "test") -> None:
            _git(root, scratch, "add", "-A")
            _git(
                root,
                scratch,
                "-c",
                "user.name=test",
                "-c",
                "user.email=test",
                "commit",
                "-q",
                "-m",
                msg,
            )

        _git(root, scratch, "init", "-q")
        for key, val in (config or {}).items():
            _git(root, scratch, "config", key, val)
        _write_tree(root, {"README.md": "base\n", **base})
        save(base_message)

        steps = list(change) if isinstance(change, Sequence) else [change]
        for idx, step in enumerate(steps):
            _write_tree(root, step)
            if idx < len(steps) - 1:
                save()
            elif commit:
                save(message)

        cmd = [sys.executable, str(GUARD_SCRIPT)]
        if commit:
            cmd.extend(["--base", f"HEAD~{len(steps)}"])
        run_env = (
            scratch if approved is None else {**scratch, "FLOOR_APPROVED": approved}
        )
        proc = subprocess.run(  # nosec B603 # invokes floor-guard.py with list argv
            cmd,
            cwd=root,
            env=run_env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )

        def extract(text: str, pat: str) -> list[str]:
            return [
                f"{m.group(1)} {m.group(2)}"
                for m in re.finditer(pat, text, re.MULTILINE)
            ]

        return GuardResult(
            status=proc.returncode,
            found=extract(proc.stderr, r"^  \[([\w-]+)\] (\S+):"),
            reported=extract(proc.stdout, r"^  \[([\w-]+)\] (\S+):"),
            approved=extract(proc.stdout, r"^  approved \[([\w-]+)\] (\S+):"),
            output=proc.stdout + proc.stderr,
        )


def is_reported(finding: str) -> bool:
    return finding.split(" ", 1)[0] in REPORTED_RULES


def edit_file(
    files: dict[str, str], path: str, old: str, new: str
) -> dict[str, str | None]:
    if old not in files[path]:
        raise AssertionError(f"fixture {path} does not contain: {old!r}")
    return {path: files[path].replace(old, new, 1)}


def add_line(
    files: dict[str, str], path: str, anchor: str, line: str
) -> dict[str, str | None]:
    return edit_file(files, path, anchor, f"{line}\n{anchor}")


def approval(rule: str, path: str, reason: str = "the reason") -> str:
    return f"Floor-approved: {rule} {path} — {reason} (the maintainer, 2026-11-24)"


class GuardTestCase(unittest.TestCase):
    """Base TestCase with concise floor-guard assertion helpers."""

    def assert_outcome(
        self,
        base: Mapping[str, str],
        change: Mapping[str, str | None] | Sequence[Mapping[str, str | None]],
        expected: str | Sequence[str],
        **options: Any,
    ) -> GuardResult:
        res = run_guard(base, change, **options)
        all_exp = [expected] if isinstance(expected, str) else list(expected)
        exp_block = sorted(e for e in all_exp if not is_reported(e))
        exp_rep = sorted(e for e in all_exp if is_reported(e))
        self.assertEqual(sorted(res.found), exp_block, res.output)
        self.assertEqual(sorted(res.reported), exp_rep, res.output)
        return res

    def assert_flags(
        self,
        base: Mapping[str, str],
        change: Mapping[str, str | None] | Sequence[Mapping[str, str | None]],
        expected: str | Sequence[str],
        **options: Any,
    ) -> GuardResult:
        all_exp = [expected] if isinstance(expected, str) else list(expected)
        self.assertTrue(
            any(not is_reported(e) for e in all_exp),
            "assert_flags expects at least one blocking finding",
        )
        res = self.assert_outcome(base, change, all_exp, **options)
        self.assertEqual(res.status, 1, res.output)
        return res

    def assert_reports(
        self,
        base: Mapping[str, str],
        change: Mapping[str, str | None] | Sequence[Mapping[str, str | None]],
        expected: str | Sequence[str],
        **options: Any,
    ) -> GuardResult:
        all_exp = [expected] if isinstance(expected, str) else list(expected)
        self.assertTrue(
            all(is_reported(e) for e in all_exp),
            "assert_reports expects reported findings only",
        )
        res = self.assert_outcome(base, change, all_exp, **options)
        self.assertEqual(res.status, 0, res.output)
        return res

    def assert_clean(
        self,
        base: Mapping[str, str],
        change: Mapping[str, str | None] | Sequence[Mapping[str, str | None]],
        **options: Any,
    ) -> GuardResult:
        res = run_guard(base, change, **options)
        self.assertEqual(res.found + res.reported, [], res.output)
        self.assertEqual(res.status, 0, res.output)
        return res

    def assert_passes(self, res: CheckResult, stage: str) -> None:
        self.assertEqual(res.status, 0, res.output)
        self.assertRegex(res.output, rf"check {re.escape(stage)}: all passed")

    def assert_refuses(self, res: CheckResult, status: int, pattern: str) -> None:
        self.assertEqual(res.status, status, res.output)
        self.assertRegex(res.output, pattern)


# ---------------------------------------------------------------------------
# Stubbed check.sh runner and fixtures
# ---------------------------------------------------------------------------

TOOLS_MD = """# Constraints

## Tools

| Tool | Version | Rule | Install |
|---|---|---|---|
| cargo-llvm-cov | 0.9.1 | exact | cargo |
| diff-cover | 9.7.2 | exact | uv |
| cargo-mutants | 27.1.0 | exact | cargo |
| cargo-nextest | 0.9.151 | exact | cargo |
| cargo-deny | 0.20.2 | exact | cargo |
| hyperfine | 2.0.0 | exact | cargo |
| gitleaks | 8.30.1 | exact | release binary |
| script (util-linux) | 2.39 | minimum | system package |
| cross | 0.2.5 | exact | cargo |
| Docker | 29 | minimum | system package |
| jq | 1.6 | minimum | system package |
| python3 | 3.10 | minimum | system package |
| check-jsonschema | 0.39.0 | exact | uv |
| zizmor | 1.32.0 | exact | uv |

## Exceptions
"""

RELEASE_TESTS: dict[str, str] = {
    "scripts/release.test.sh": "#!/bin/sh\n",
    "scripts/install-gitleaks.test.sh": "#!/bin/sh\n",
    "scripts/workflow-schemas.test.sh": "#!/bin/sh\n",
}

REHEARSAL: dict[str, str] = {
    "scripts/ci-rehearsal.sh": (
        "#!/bin/sh\n"
        'case " $* " in *" --fits "*)\n'
        '  echo "${SB_REHEARSAL_RUNNERS-unset} ${SB_REHEARSAL_DRIVERS-unset} $*" >>"$STUB_LOG.fits"\n'
        '  echo "ci-rehearsal: of 36 CPUs and 64 GB, stubbed"; exit "${REHEARSAL_FITS:-0}" ;;\n'
        "esac\n"
        'printf \'%s|%s|%s|%s|%s\\n\' ci-rehearsal - - - "$*" >>"$STUB_LOG"\n'
        'case " $* " in *" --containers "*) kind=containers other=task ;; *) kind=task other=containers ;; esac\n'
        'echo "$kind ${SB_REHEARSAL_RUNNERS-unset} ${SB_REHEARSAL_DRIVERS-unset} ${SB_REHEARSAL_CPUS-unset}'
        ' ${SB_REHEARSAL_MEMORY_GB-unset} ${SB_REHEARSAL_CGROUP-unset}" >>"$STUB_LOG.shared"\n'
        'echo "rehearsal stub: $kind"\n'
        'if [ -n "${REHEARSAL_MEET:-}" ]; then\n'
        '  m=$REHEARSAL_MEET; : >"$m/$kind.running"; n=0\n'
        '  while [ ! -e "$m/$other.running" ] && [ $((n += 1)) -lt 100 ]; do sleep 0.05; done\n'
        '  if [ -e "$m/$other.running" ]; then\n'
        '    : >"$m/$kind.saw"; n=0\n'
        '    while [ ! -e "$m/$other.saw" ] && [ $((n += 1)) -lt 100 ]; do sleep 0.05; done\n'
        '    echo "rehearsal stub: $kind met $other"\n'
        '  else echo "rehearsal stub: $kind ran alone"; fi\n'
        '  rm -f "$m/$kind.running"\n'
        "fi\n"
        'if [ -n "${STOP_RUN:-}" ]; then\n'
        '  $STOP_SLEEP 60 "$STOP_MARK" </dev/null >/dev/null 2>&1 &\n'
        '  : >"$STOP_RUN.$kind"; n=0\n'
        "  if [ $kind = containers ]; then\n"
        '    while [ ! -e "$STOP_RUN.task" ] && [ $((n += 1)) -lt 200 ]; do sleep 0.05; done\n'
        '    echo ready >"$STOP_RUN"\n'
        "  fi\n"
        "  wait\n"
        "fi\n"
        'if [ $kind = containers ]; then exit "${REHEARSAL_STATUS_CONTAINERS:-${REHEARSAL_STATUS:-0}}"; fi\n'
        'exit "${REHEARSAL_STATUS:-0}"\n'
    ),
}

HANGUP: dict[str, str] = {
    "crates/sb/tests/hangup-systemd.sh": (
        "#!/bin/sh\n"
        'printf \'%s|%s|%s|%s|%s\\n\' hangup-systemd - - - "$*" >>"$STUB_LOG"\n'
        'echo "RESULT: a_session_scope_stop_takes_the_grace stubbed"\n'
        'exit "${HANGUP_STATUS:-0}"\n'
    ),
}

WORKFLOWS: dict[str, str] = {
    ".github/workflows/ci.yml": "on: push\n",
    ".github/actions/a/action.yml": "runs:\n  using: composite\n",
}

VERSIONS: dict[str, str | None] = {
    "cargo-llvm-cov": "0.9.1",
    "diff-cover": "9.7.2",
    "cargo-mutants": "27.1.0",
    "cargo-nextest": "0.9.151",
    "cargo-deny": "0.20.2",
    "hyperfine": "2.0.0",
    "gitleaks": "8.30.1",
    "script": "2.39.3",
    "cross": "0.2.5",
    "docker": "29.7.2",
    "jq": "1.7.1",
    "python3": "3.12.3",
    "check-jsonschema": "0.39.0",
    "zizmor": "1.32.0",
}

WORKSPACE_CRATES = (
    "ansible",
    "boxes",
    "cli-core",
    "completion",
    "config",
    "docker",
    "exec",
    "foo",
    "host",
    "journal",
    "motd",
    "ops",
    "python-env",
    "release",
    "repo",
    "sb",
    "term-ui",
    "toilet",
    "tui",
)


def _manifest(name: str) -> str:
    return f'[package]\nname = "{name}"\n\n[lints]\nworkspace = true\n'


CRATES: dict[str, str] = {
    **{
        f"crates/{c}/Cargo.toml": _manifest("sb" if c == "sb" else f"sb-{c}")
        for c in WORKSPACE_CRATES
    },
    "crates/foo/src/doc.rs": "/// ```\n/// assert!(true);\n/// ```\n",
    "deny.toml": (
        "[bans]\ndeny = [\n"
        + "\n".join(
            f'    {{ crate = "sb-{c}", wrappers = ["sb"] }},'
            for c in WORKSPACE_CRATES
            if c != "sb"
        )
        + "\n]\n"
    ),
}


def build_stubs(versions: dict[str, str | None], arch: str) -> dict[str, str]:
    log_line = (
        'printf \'%s|%s|%s|%s|%s\\n\' "$(basename "$0")" '
        '"${CARGO_TARGET_DIR-unset}" "${CARGO_BUILD_TARGET_DIR-unset}" '
        '"${CARGO_LLVM_COV_TARGET_DIR-unset}" "$*" >>"$STUB_LOG"\n'
    )
    cargo_tools = (
        "cargo-deny",
        "cargo-llvm-cov",
        "cargo-mutants",
        "cargo-nextest",
        "cross",
        "hyperfine",
    )

    def is_own(t: str) -> bool:
        val = versions.get(t)
        return isinstance(val, str) and val.startswith("own ")

    installed = "".join(
        f"{t} v{versions[t]}:\n    {t}\n"
        for t in cargo_tools
        if versions.get(t) and versions[t] != "not-from-cargo" and not is_own(t)
    )

    def own_version(t: str) -> str:
        val = versions.get(t)
        if not val or val == "not-from-cargo":
            return ""
        cleaned = re.sub(r" \(.*\)$", "", val.removeprefix("own "))
        return f"{t} {cleaned}"

    def cargo_version(t: str) -> str:
        return f'if [ "$2" = --version ]; then echo "{own_version(t)}"; exit 0; fi\n'

    def version_flag(text: str) -> str:
        return (
            'if [ "$1" = --version ]; then echo "warning: 3 settings ignored" >&2; '
            f'echo "{text}"; exit 0; fi\n'
        )

    cargo_body = (
        f'if [ "$1 $2" = "install --list" ]; then printf \'%s\' "{installed}"; exit 0; fi\n'
        'case "$1 $2" in "llvm-cov --version" | "mutants --version" | '
        '"nextest --version" | "deny --version") exec "cargo-$1" "$@" ;; esac\n'
        'run=$1; [ "$1" = test ] && case " $* " in *" --doc "*) run=doc ;; '
        '*" --no-run "*) run=build ;; *" release-tests "*) run=release ;; esac\n'
        'if [ "$1" = tree ] && [ -z "${NO_PQ:-}" ]; then echo \'rustls feature "prefer-post-quantum"\'; fi\n'
        'if [ "$1" = llvm-cov ]; then\n'
        '  o=; for a in "$@"; do [ "$o" = next ] && o="$a"; [ "$a" = --output-path ] && o=next; done\n'
        '  if [ -n "$o" ] && [ "$o" != next ]; then\n'
        '    : >"$o"\n'
        '    if [ -z "${COV_NONE:-}" ]; then '
        "printf 'SF:%s/crates/foo/src/lib.rs\\nFNF:%s\\nFNH:%s\\nLF:%s\\nLH:%s\\nend_of_record\\n' "
        '"$PWD" "${COV_FNF:-100}" "${COV_FNH:-99}" "${COV_LF:-1000}" "${COV_LH:-990}" >>"$o"; fi\n'
        '    printf \'SF:%s/tools/p/src/lib.rs\\nFNF:50\\nFNH:0\\nLF:500\\nLH:0\\nend_of_record\\n\' "$PWD" >>"$o"\n'
        "  fi\n"
        "fi\n"
        "env | grep -E '^(NEXTEST|CARGO_MUTANTS)_' >>\"$STUB_LOG.nextest-env\" || true\n"
        'if [ "$1" = mutants ] && [ -n "${LEAK_PIDS:-}" ]; then\n'
        '  case " $* " in *" --list "*) case " $* " in *" -p sb-foo "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()" ;; esac; exit 0 ;; esac\n'
        '  echo "${TMPDIR-unset}" >"$LEAK_PIDS.tmpdir"\n'
        '  copy="${TMPDIR:-/tmp}/cargo-mutants-repo-stub.tmp"; $LEAK_MKDIR -p "$copy/target/debug" "$LEAK_DECOY_DIR"\n'
        '  $LEAK_CP "$LEAK_SLEEP" "$copy/target/debug/sleep"; $LEAK_CP "$LEAK_SLEEP" "$LEAK_DECOY_DIR/sleep"\n'
        '  for c in "$copy/target/debug/sleep" "$LEAK_DECOY_DIR/sleep"; do if "$c" 0; then echo runs; else echo "fails ($?)"; fi; done >"$LEAK_PIDS.copies" 2>&1\n'
        "  k=0\n"
        '  for exe in "$copy/target/debug/sleep" "$LEAK_DECOY_DIR/sleep"; do\n'
        "    k=$((k + 1))\n"
        '    $LEAK_SETSID /bin/sh -c \'trap "" HUP INT TERM; echo $$ >>"$1"; exec "$0" 600\' "$exe" "$LEAK_PIDS" </dev/null >/dev/null 2>&1 &\n'
        '    n=0; while [ "$($LEAK_WC -l <"$LEAK_PIDS")" -lt "$k" ] && [ $((n += 1)) -lt 100 ]; do $LEAK_SLEEP 0.05; done\n'
        "  done\n"
        '  ( cd "$copy" && $LEAK_SETSID /bin/sh -c \'trap "" HUP INT TERM; echo $$ >>"$1"; exec "$0" 600\' "$LEAK_SLEEP" "$LEAK_PIDS" </dev/null >/dev/null 2>&1 & )\n'
        '  n=0; while [ "$($LEAK_WC -l <"$LEAK_PIDS")" -lt 3 ] && [ $((n += 1)) -lt 100 ]; do $LEAK_SLEEP 0.05; done\n'
        "  $LEAK_SLEEP 0.2\n"
        '  $LEAK_RM -rf "$copy"\n'
        '  while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done\n'
        '  $LEAK_MKDIR -p "$out/mutants.out"\n'
        '  echo \'{"caught":1,"missed":0,"timeout":0}\' >"$out/mutants.out/outcomes.json"\n'
        "  exit 0\n"
        "fi\n"
        'if [ "$1" = mutants ] && [ -n "${LEAK_DURING:-}" ]; then\n'
        '  case " $* " in *" --list "*) case " $* " in *" -p sb-foo "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()" ;; esac; exit 0 ;; esac\n'
        '  copy="${TMPDIR:-/tmp}/cargo-mutants-repo-stub.tmp"; $LEAK_MKDIR -p "$copy/target/debug" "$LEAK_DECOY_DIR"\n'
        '  $LEAK_CP "$LEAK_SLEEP" "$copy/target/debug/sleep"; $LEAK_CP "$LEAK_SLEEP" "$LEAK_DECOY_DIR/sleep"\n'
        '  for c in "$copy/target/debug/sleep" "$LEAK_DECOY_DIR/sleep"; do if "$c" 0; then echo runs; else echo "fails ($?)"; fi; done >"$LEAK_DURING.copies" 2>&1\n'
        '  "$copy/target/debug/sleep" 600 </dev/null >/dev/null 2>&1 &\n'
        "  live=$!\n"
        "  k=0\n"
        '  for exe in "$copy/target/debug/sleep" "$LEAK_DECOY_DIR/sleep"; do\n'
        "    k=$((k + 1))\n"
        '    ( $LEAK_SETSID /bin/sh -c \'trap "" HUP INT TERM; echo $$ >>"$1"; exec "$0" 600\' "$exe" "$LEAK_DURING" </dev/null >/dev/null 2>&1 & )\n'
        '    n=0; while [ "$($LEAK_WC -l <"$LEAK_DURING")" -lt "$k" ] && [ $((n += 1)) -lt 100 ]; do $LEAK_SLEEP 0.05; done\n'
        "  done\n"
        '  ( cd "$copy" && $LEAK_SETSID /bin/sh -c \'trap "" HUP INT TERM; echo $$ >>"$1"; exec "$0" 600\' "$LEAK_SLEEP" "$LEAK_DURING" </dev/null >/dev/null 2>&1 & )\n'
        '  n=0; while [ "$($LEAK_WC -l <"$LEAK_DURING")" -lt 3 ] && [ $((n += 1)) -lt 100 ]; do $LEAK_SLEEP 0.05; done\n'
        '  read -r orphan <"$LEAK_DURING"\n'
        '  { read -r _; read -r _; read -r shell; } <"$LEAK_DURING"\n'
        '  n=0; while { $LEAK_READLINK "/proc/$orphan/exe" || $LEAK_READLINK "/proc/$shell/exe"; } >/dev/null 2>&1 && [ $((n += 1)) -lt 200 ]; do $LEAK_SLEEP 0.1; done\n'
        '  for p in "orphan $orphan" "live $live" "shell $shell"; do\n'
        '    if $LEAK_READLINK "/proc/${p#* }/exe" >/dev/null 2>&1; then echo "${p% *}" >>"$LEAK_DURING.result"; fi\n'
        "  done\n"
        '  kill -KILL "$live"; wait "$live" || true\n'
        '  $LEAK_RM -rf "$copy"\n'
        '  while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done\n'
        '  $LEAK_MKDIR -p "$out/mutants.out"\n'
        '  echo \'{"caught":1,"missed":0,"timeout":0}\' >"$out/mutants.out/outcomes.json"\n'
        "  exit 0\n"
        "fi\n"
        'if [ "$1" = mutants ] && [ -n "${LEAK_KILLED:-}" ]; then\n'
        '  case " $* " in *" --list "*) case " $* " in *" -p sb-foo "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()" ;; esac; exit 0 ;; esac\n'
        '  echo "${TMPDIR-unset}" >"$LEAK_KILLED.tmpdir"\n'
        '  copy="${TMPDIR:-/tmp}/cargo-mutants-repo-stub.tmp"; $LEAK_MKDIR -p "$copy"\n'
        '  ( cd "$copy" && $LEAK_SETSID /bin/sh -c \'trap "" HUP INT TERM; echo $$ >>"$1"; exec "$0" 600\' "$LEAK_SLEEP" "$LEAK_KILLED" </dev/null >/dev/null 2>&1 & )\n'
        '  n=0; while [ "$($LEAK_WC -l <"$LEAK_KILLED")" -lt 1 ] && [ $((n += 1)) -lt 100 ]; do $LEAK_SLEEP 0.05; done\n'
        '  if [ -n "${LEAK_KILL_SWEEPER:-}" ]; then for p in $($LEAK_KILL_SWEEPER -P "$PPID"); do [ "$p" = $$ ] || kill -KILL "$p"; done; fi\n'
        '  kill -KILL "$PPID"\n'
        '  read -r shell <"$LEAK_KILLED"\n'
        '  n=0; [ -n "${LEAK_KILL_SWEEPER:-}" ] && n=200\n'
        '  while { $LEAK_READLINK "/proc/$shell/exe" >/dev/null 2>&1 || [ -d "$copy" ]; } && [ $((n += 1)) -lt 200 ]; do $LEAK_SLEEP 0.1; done\n'
        '  if $LEAK_READLINK "/proc/$shell/exe" >/dev/null 2>&1; then echo shell >>"$LEAK_KILLED.result"; fi\n'
        '  if [ -d "$copy" ]; then echo copy >>"$LEAK_KILLED.result"; fi\n'
        "  exit 0\n"
        "fi\n"
        'if [ "$1" = mutants ] && [ -n "${LEAK_STUCK:-}" ]; then\n'
        '  case " $* " in *" --list "*) case " $* " in *" -p sb-foo "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()" ;; esac; exit 0 ;; esac\n'
        '  echo "${TMPDIR-unset}" >"$LEAK_STUCK.tmpdir"\n'
        '  copy="${TMPDIR:-/tmp}/cargo-mutants-repo-stub.tmp"; $LEAK_MKDIR -p "$copy"\n'
        "  ( i=0; while [ $((i += 1)) -le 1200 ]; do\n"
        '      ( cd "$copy" && exec /bin/sh -c \'echo $$ >>"$1"; exec "$0" 600\' "$LEAK_SLEEP" "$LEAK_STUCK" ) </dev/null >/dev/null 2>&1 &\n'
        "      $LEAK_SLEEP 0.05\n"
        "    done ) </dev/null >/dev/null 2>&1 &\n"
        '  echo $! >>"$LEAK_STUCK"\n'
        '  while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done\n'
        '  $LEAK_MKDIR -p "$out/mutants.out"\n'
        '  echo \'{"caught":1,"missed":0,"timeout":0}\' >"$out/mutants.out/outcomes.json"\n'
        "  exit 0\n"
        "fi\n"
        'if [ "$1" = mutants ] && [ -n "${SANDBOX_PROBE:-}" ]; then\n'
        '  case " $* " in *" --list "*) case " $* " in *" -p sb-foo "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()" ;; esac; exit 0 ;; esac\n'
        '  while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done\n'
        '  $SANDBOX_MKDIR -p "$out/mutants.out"\n'
        '  for w in "host $SANDBOX_PROBE/written" "tmpdir ${TMPDIR:-/tmp}/written" "output $out/mutants.out/written"; do\n'
        '    if (echo mutant >"${w#* }") 2>/dev/null; then echo "${w%% *} ok"; else echo "${w%% *} refused"; fi >>"$SANDBOX_RESULT"\n'
        "  done\n"
        '  cat /proc/self/mountinfo >"$SANDBOX_RESULT.mountinfo"\n'
        '  $SANDBOX_READLINK /proc/self/ns/net >"$SANDBOX_RESULT.net"\n'
        '  $SANDBOX_LS -A /run >"$SANDBOX_RESULT.run"\n'
        '  echo \'{"caught":1,"missed":0,"timeout":0}\' >"$out/mutants.out/outcomes.json"\n'
        "  exit 0\n"
        "fi\n"
        'if [ -n "${TEST_SANDBOX_PROBE:-}" ]; then case "$1" in llvm-cov | test | nextest)\n'
        '  for w in "host $TEST_SANDBOX_PROBE/written" "etc $TEST_SANDBOX_ETC" "tmpdir ${TMPDIR:-/tmp}/written" "target target/written"; do\n'
        '    if (echo test >"${w#* }") 2>/dev/null; then echo "$run ${w%% *} ok"; else echo "$run ${w%% *} refused"; fi >>"$TEST_SANDBOX_RESULT"\n'
        "  done\n"
        '  if mkdir "/tmp/$TEST_SANDBOX_TMP_CHILD" 2>/dev/null; then echo "$run tmp ok"; else echo "$run tmp refused"; fi >>"$TEST_SANDBOX_RESULT"\n'
        '  cat /proc/self/mountinfo >"$TEST_SANDBOX_RESULT.mountinfo.$run"\n'
        '  $SANDBOX_READLINK /proc/self/ns/net >"$TEST_SANDBOX_RESULT.net.$run"\n'
        '  $SANDBOX_READLINK /proc/self/ns/pid >"$TEST_SANDBOX_RESULT.pid.$run"\n'
        '  $SANDBOX_LS -A /run >"$TEST_SANDBOX_RESULT.run.$run"\n'
        '  $SANDBOX_STAT -c "%a %u" /tmp >"$TEST_SANDBOX_RESULT.tmpmode.$run" ;;\n'
        "esac; fi\n"
        'if [ "$1" = llvm-cov ] && [ -n "${TEST_WRITES_ETC:-}" ]; then\n'
        '  echo test >"$TEST_WRITES_ETC" || { echo "the test could not write $TEST_WRITES_ETC"; exit 101; }\n'
        "fi\n"
        'if [ -n "${SIGNALS_PROBE:-}" ]; then case "$1" in llvm-cov | test | nextest)\n'
        '  while read -r k v; do [ "$k" = SigIgn: ] && echo "$run $v" >>"$SIGNALS_PROBE"; done </proc/$$/status ;;\n'
        "esac; fi\n"
        'if [ -n "${STUB_SKIPS:-}" ]; then case "$1" in llvm-cov | test | nextest | mutants)\n'
        '  case " $* " in *" --list "* | *" --no-run "*) ;; *)\n'
        '    ( IFS=,; for n in $STUB_SKIPS; do for _ in 1 2; do echo "skipped: $run::$n (crates/foo/tests/t.rs): needs root" >>"${SB_TEST_SKIPS:?}"; done; done ) ;;\n'
        "  esac ;;\n"
        "esac; fi\n"
        'if [ -n "${GIT_CONFIG_PROBE:-}" ]; then case "$1" in llvm-cov | test | nextest | mutants)\n'
        '  case " $* " in *" --list "*) ;; *)\n'
        '    st() { if [ "$1" = "${TMPDIR:-}/empty.gitconfig" ] && [ -f "$1" ] && [ ! -s "$1" ]; then echo empty; else echo "$1"; fi; }\n'
        '    x=${XDG_CONFIG_HOME-unset}; case $x in "${TMPDIR:-}"/*) [ -e "$x" ] || x=none ;; esac\n'
        '    echo "$run $(st "${GIT_CONFIG_GLOBAL-unset}") $(st "${GIT_CONFIG_SYSTEM-unset}") $x ${GIT_CONFIG-unset} ${GIT_CONFIG_COUNT-unset} ${GIT_CONFIG_PARAMETERS-unset}" >>"$GIT_CONFIG_PROBE" ;;\n'
        "  esac ;;\n"
        "esac; fi\n"
        'if [ "$1" = mutants ] && { [ -n "${MUTANTS_LISTED:-}" ] || [ -n "${MUTANTS_LISTED_JOURNAL:-}" ]; }; then\n'
        '  case " $* " in *" -p sb-foo "*) o="${MUTANTS_LISTED:-}" ;; *" -p sb-journal "*) o="${MUTANTS_LISTED_JOURNAL:-}" ;; *) o= ;; esac\n'
        '  case " $* " in *" --list "*) [ -n "$o" ] && echo "crates/foo/src/lib.rs:1:1: replace f with ()"; exit 0 ;; esac\n'
        '  while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done\n'
        '  mkdir -p "$out/mutants.out"\n'
        '  [ -n "${MUTANTS_NO_OUTCOMES:-}" ] || echo "$o" >"$out/mutants.out/outcomes.json"\n'
        '  exit "${MUTANTS_EXIT:-0}"\n'
        "fi\n"
        'case "$1" in llvm-cov | test | nextest) printf \'%s %s\\n\' "$run" "${SB_TEST_ROOT-unset}" >>"$STUB_LOG.root" ;; esac\n'
        'if [ -n "${RUN_FAILS_AT:-}" ] && [ "$run" = "$RUN_FAILS_AT" ]; then exit 101; fi\n'
        'if [ -n "${SB_TEST_BINARY:-}" ]; then case "$1" in test | nextest)\n'
        '  printf \'%s %s\\n\' "$1" "$SB_TEST_BINARY" >>"$STUB_LOG.binary"\n'
        '  [ -z "${BINARY_RUN_FAILS:-}" ] || exit 101 ;;\n'
        "esac; fi\n"
        'if [ -n "${STOP_RUN:-}" ] && [ "$run" = "$STOP_RUN_AT" ]; then\n'
        '  case " $* " in *" --list "*) echo "crates/foo/src/lib.rs:1:1: replace f with ()"; exit 0 ;; esac\n'
        '  $STOP_SLEEP 60 "$STOP_MARK" </dev/null >/dev/null 2>&1 &\n'
        '  echo ready >"$STOP_RUN"\n'
        '  exec $STOP_SLEEP 60 "$STOP_MARK" </dev/null >/dev/null 2>&1\n'
        "fi\n"
    )

    gitleaks_ver = (
        "version is set by build process"
        if versions.get("gitleaks") == "go-build"
        else str(versions.get("gitleaks", ""))
    )

    raw_stubs: dict[str, str] = {
        "cargo": cargo_body,
        "cargo-llvm-cov": cargo_version("cargo-llvm-cov"),
        "cargo-mutants": cargo_version("cargo-mutants"),
        "cargo-nextest": cargo_version("cargo-nextest"),
        "cargo-deny": cargo_version("cargo-deny"),
        "hyperfine": (
            f'if [ "$1" = --version ]; then echo "{own_version("hyperfine")}"; exit 0; fi\n'
            'o=; p=; for a in "$@"; do [ "$p" = --export-json ] && o="$a"; p="$a"; done\n'
            'if [ -n "$o" ]; then\n'
            "  m=${HYPERFINE_MEDIAN:-0.003}; h=${HYPERFINE_MEDIAN_HELP:-$m}\n"
            '  s="{\\"time_wall_clock\\":{\\"median\\":$m}}"; t="{\\"time_wall_clock\\":{\\"median\\":$h}}"\n'
            "  [ -n \"${HYPERFINE_NO_MEDIAN:-}\" ] && s='{}' && t='{}'\n"
            '  printf \'{"results":[{"command":"target/release/sb --help","summary":%s},{"command":"target/release/sb version","summary":%s}]}\\n\' "$t" "$s" >"$o"\n'
            "fi\n"
        ),
        # A toolchain's directory without `rustup` in it.
        "rustup": 'if [ "$1 $2" = "which rustc" ]; then echo /usr/bin/rustc; fi\n',
        # As cross 0.2.5: the version, then with `rustup` on PATH a
        # toolchain sync, and without it exit 1.
        "cross": (
            f'if [ "$1" = --version ]; then echo "{own_version("cross")}"; '
            "command -v rustup >&2 && { "
            "echo 'cross|unset|unset|unset|synced a toolchain' >>\"$STUB_LOG\"; exit 0; }; "
            "exit 1; fi\n"
            't=x86_64-unknown-linux-gnu; p=; for a in "$@"; do [ "$p" = --target ] && t="$a"; p="$a"; done\n'
            'mkdir -p "$CARGO_TARGET_DIR/$t/production"\n'
            'printf sb >"$CARGO_TARGET_DIR/$t/production/sb"\n'
            'printf \'%s\\n\' "${CROSS_CONTAINER_OPTS-unset}" >>"$STUB_LOG.cross-opts"\n'
            'if [ -n "${SIZE_BYTES:-}" ] && [ "$t" = x86_64-unknown-linux-gnu ]; then '
            'truncate -s "$SIZE_BYTES" "$CARGO_TARGET_DIR/$t/production/sb"; fi\n'
        ),
        "diff-cover": version_flag(f"diff-cover {versions.get('diff-cover', '')}"),
        "script": version_flag(f"script from util-linux {versions.get('script', '')}"),
        "docker": (
            version_flag(f"Docker version {versions.get('docker', '')}, build a7dcaa6")
            + 'if [ -n "${DOCKER_DOWN:-}" ]; then echo "Cannot connect to the Docker daemon" >&2; exit 125; fi\n'
            'case " $* " in *" qemu-aarch64-static "*) [ -n "${QEMU_FAILS:-}" ] && '
            '{ echo "qemu: exec format error" >&2; exit 1; } ;; esac\n'
            'if [ "$1 $2" = "image inspect" ]; then [ -n "${QEMU_IMAGE_PRESENT:-}" ]; exit; fi\n'
            'case " $* " in *" ubuntu:${DOCKER_FAILS:-none} "*) echo "sb: GLIBC_2.39 not found" >&2; exit 1 ;; esac\n'
            'echo "Saltbox CLI version: 0.1.0"\n'
        ),
        "jq": version_flag(f"jq-{versions.get('jq', '')}"),
        # Real python3 runs check.sh's JSON verdicts (mutation score, startup
        # medians) and unittest checks; this stub answers --version alone and
        # short-circuits floor-guard.py and scripts/tests/run.py.
        "python3": (
            version_flag(f"Python {versions.get('python3', '')}")
            + 'case "$*" in *floor-guard.py* | *scripts/tests/run.py*) exit 0 ;; esac\n'
            + f"exec '{sys.executable}' \"$@\"\n"
        ),
        "check-jsonschema": (
            version_flag(
                f"check-jsonschema, version {versions.get('check-jsonschema', '')}"
            )
            + 'if [ "${WORKFLOW_FINDING:-}" = check-jsonschema ]; then '
            'echo "Schema validation errors were encountered."; exit 1; fi\n'
        ),
        "zizmor": (
            version_flag(f"zizmor {versions.get('zizmor', '')}")
            + 'if [ "${WORKFLOW_FINDING:-}" = zizmor ]; then '
            'echo "error[unpinned-uses]: unpinned action reference"; exit 14; fi\n'
        ),
        "gitleaks": (
            f'if [ "$1" = version ]; then echo "{gitleaks_ver}"; exit 0; fi\n'
            'cat >"$STUB_LOG.gitleaks"\n'
        ),
        "uname": f"echo {arch}\n",
        "timeout": (
            "k=$1; shift 2\n"
            'run=$2; [ "$2" = test ] && case " $* " in *" --doc "*) run=doc ;; *" release-tests "*) run=release ;; esac\n'
            f'if [ "$1" = cargo ] && [ "${{TIMEOUT_EXPIRES:-}}" = "$run" ]; then exec "{REAL_TIMEOUT}" "$k" 1 sleep 30; fi\n'
            f'exec "{REAL_TIMEOUT}" "$k" 1800 "$@"\n'
        ),
    }
    return {
        name: f"#!/bin/sh\n{log_line}{body}"
        for name, body in raw_stubs.items()
        if versions.get(name, "__present__") is not None
    }


def run_name(args: str) -> str:
    sub = args.split(" ", 1)[0]
    padded = f" {args} "
    if sub != "test":
        return sub
    if " --doc " in padded:
        return "doc"
    if " --no-run " in padded:
        return "build"
    if " release-tests " in padded:
        return "release"
    return "test"


def check_run(
    stage: str,
    *,
    files: Mapping[str, str | None] | None = None,
    work: Mapping[str, str | None] | None = None,
    commits: Sequence[str] | None = None,
    side: Sequence[str] | None = None,
    base: str = "HEAD",
    versions: Mapping[str, str | None] | None = None,
    arch: str = "x86_64",
    moves: Sequence[tuple[str, str]] | None = None,
    log_dir: Path | None = None,
    stop_when: Path | None = None,
    env: Mapping[str, str] | None = None,
    config: Mapping[str, str] | None = None,
) -> CheckResult:
    """Run scripts/check.sh in an isolated scratch repository with stubbed tools."""
    with tempfile.TemporaryDirectory(prefix="check-sh-") as tmp_root:
        base_dir = Path(tmp_root)
        logs = log_dir if log_dir is not None else base_dir / "logs"
        logs.mkdir(parents=True, exist_ok=True)
        bin_dir = base_dir / "stub-bin"
        repo_dir = base_dir / "repo"
        log_file = logs / "stub.log"

        merged_versions = {**VERSIONS, **(versions or {})}
        _write_tree(bin_dir, build_stubs(merged_versions, arch), mode=0o755)

        sys_dir = base_dir / "sys-bin"
        sys_dir.mkdir()
        for tool in SYSTEM_TOOLS:
            (sys_dir / tool).symlink_to(SYSTEM_TOOL_PATHS[tool])

        id_stub = bin_dir / "id"
        id_stub.write_text(
            '#!/bin/sh\nif [ -n "${STUB_UID:-}" ] && [ "$*" = -u ]; then echo "$STUB_UID"; exit 0; fi\n'
            f'exec "{sys_dir / "id"}" "$@"\n',
            encoding="utf-8",
        )
        id_stub.chmod(0o755)

        nproc_stub = bin_dir / "nproc"
        nproc_stub.write_text(
            '#!/bin/sh\nif [ "${STUB_NPROC:-}" != host ]; then echo "${STUB_NPROC:-64}"; exit 0; fi\n'
            f'exec "{REAL_NPROC}" "$@"\n',
            encoding="utf-8",
        )
        nproc_stub.chmod(0o755)

        log_file.write_text("", encoding="utf-8")
        scratch_tmp = base_dir / "tmp"
        scratch_tmp.mkdir()

        scratch_env = {
            **SCRATCH_BASE_ENV,
            "HOME": str(base_dir),
            "XDG_CONFIG_HOME": str(base_dir),
            "PATH": f"{bin_dir}:{sys_dir}",
            "STUB_LOG": str(log_file),
            "TMPDIR": str(scratch_tmp),
            "GITHUB_ACTIONS": "",
            **(env or {}),
        }

        (repo_dir / "target").mkdir(parents=True, exist_ok=True)
        (repo_dir / "target" / "test-logs").symlink_to(logs)
        _git(repo_dir, scratch_env, "init", "-q")

        repo_files: dict[str, str | None] = {
            "scripts/check.sh": (SCRIPTS_DIR / "check.sh").read_text(encoding="utf-8"),
            "scripts/sandbox-exec.py": (SCRIPTS_DIR / "sandbox-exec.py").read_text(
                encoding="utf-8"
            ),
            "build/qemu.Dockerfile": (
                REPO_ROOT / "build" / "qemu.Dockerfile"
            ).read_text(encoding="utf-8"),
            "scripts/check-commit-messages.sh": (
                SCRIPTS_DIR / "check-commit-messages.sh"
            ).read_text(encoding="utf-8"),
            **RELEASE_TESTS,
            **REHEARSAL,
            **HANGUP,
            **WORKFLOWS,
            "CONSTRAINTS.md": TOOLS_MD,
            ".gitignore": "/target/\n",
            **CRATES,
            **(files or {}),
        }
        _write_tree(repo_dir, repo_files, mode=0o755)

        def commit(msg: str) -> None:
            _git(
                repo_dir,
                scratch_env,
                "-c",
                "user.name=test",
                "-c",
                "user.email=test",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                msg,
            )

        _git(repo_dir, scratch_env, "add", "-A")
        commit("chore: base\n\nReview: none, a test fixture")
        if side:
            _git(repo_dir, scratch_env, "checkout", "-q", "-b", "side")
            for msg in side:
                commit(msg)
            _git(repo_dir, scratch_env, "checkout", "-q", "-")
        for msg in commits or []:
            commit(msg)
        for key, val in (config or {}).items():
            _git(repo_dir, scratch_env, "config", key, val)
        if work:
            _write_tree(repo_dir, work)
        for src_rel, dst_rel in moves or []:
            (repo_dir / dst_rel).parent.mkdir(parents=True, exist_ok=True)
            _git(repo_dir, scratch_env, "mv", src_rel, dst_rel)

        if stop_when is not None:
            wrap = (
                'bash scripts/check.sh "$1" "$2" & p=$!; n=0\n'
                'while [ ! -e "$3" ] && [ $((n += 1)) -lt 1200 ]; do sleep 0.05; done\n'
                '"$STOP_PGREP" -f -- "$STOP_MARK" | "$STOP_WC" -l >"$3.count"\n'
                'kill -TERM "$p"; wait "$p"\n'
            )
            cmd = ["bash", "-c", wrap, "stop", stage, base, str(stop_when)]
        else:
            cmd = ["bash", "scripts/check.sh", stage, base]

        # Reap check.sh via wait() while draining stdout/stderr in a background
        # thread: if a test SIGKILLs check.sh, its mutation sweeper checks
        # `kill -0 $parent`, which succeeds until the zombie is reaped.
        # Waiting first avoids deadlocking against the sweeper holding the pipe.
        proc = subprocess.Popen(  # nosec B603 # runs stubbed check.sh in scratch repo
            cmd,
            cwd=repo_dir,
            env=scratch_env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        chunks: list[bytes] = []

        def _drain() -> None:
            stream = proc.stdout
            if stream is None:
                return
            while True:
                data = stream.read(65536)
                if not data:
                    break
                chunks.append(data)

        reader = threading.Thread(target=_drain, daemon=True)
        reader.start()
        returncode = proc.wait()
        reader.join(timeout=30.0)
        if proc.stdout is not None:
            proc.stdout.close()
        output = b"".join(chunks).decode("utf-8", errors="replace")

        calls: list[ToolCall] = []
        for raw_line in log_file.read_text(encoding="utf-8").splitlines():
            if not raw_line:
                continue
            parts = raw_line.split("|")
            if len(parts) < 5:
                continue
            calls.append(
                ToolCall(
                    tool=parts[0],
                    target=parts[1],
                    build_target=parts[2],
                    cov_target=parts[3],
                    args="|".join(parts[4:]),
                )
            )

        def read_opt(p: Path) -> str | None:
            try:
                return p.read_text(encoding="utf-8", errors="replace")
            except OSError:
                return None

        return CheckResult(
            status=returncode,
            output=output,
            calls=calls,
            root=str(repo_dir),
            gitleaks_input=read_opt(Path(f"{log_file}.gitleaks")),
            changes_diff=read_opt(repo_dir / "target" / "changes.diff"),
            cross_opts=read_opt(Path(f"{log_file}.cross-opts")),
            nextest_env=read_opt(Path(f"{log_file}.nextest-env")),
            root_tests=read_opt(Path(f"{log_file}.root")),
            binary_runs=read_opt(Path(f"{log_file}.binary")),
            rehearsal_shared=read_opt(Path(f"{log_file}.shared")),
            rehearsal_fits=read_opt(Path(f"{log_file}.fits")),
        )
