"""Rule tests for scripts/floor-guard.py."""

from __future__ import annotations

import unittest

from harness import (
    SCRATCH_BASE_ENV,
    GuardTestCase,
    add_line,
    approval,
    edit_file,
    run_guard,
)

CHECK = "scripts/check.sh"
CHECK_SH: dict[str, str] = {
    CHECK: """#!/usr/bin/env bash
set -euo pipefail
# Thresholds: keep in step with CONSTRAINTS.md.
COVERAGE_MIN=90       # % of changed lines covered
SIZE_MAX_BYTES=45711520 # production glibc binary
step() { printf '== %s\\n' "$1"; }
fast() {
  step "clippy (warnings are errors)"
  cargo clippy --workspace --all-targets --quiet -- -D warnings
  step "floor guard"
  python3 scripts/floor-guard.py --base "$base"
}
declare -A MUTATION_TESTERS=()
# sb-journal: judged by its own tests and sb-host's.
MUTATION_TESTERS[sb-journal]="sb-host"
for c in "${!MUTATION_TESTERS[@]}"; do echo "${MUTATION_TESTERS[$c]}"; done
fast
""",
}

DENY = "deny.toml"
IGNORE_LINE = '    { id = "RUSTSEC-2025-0141", reason = "E1: bincode via syntect" },\n'
DENY_TOML: dict[str, str] = {
    DENY: f"""[advisories]
# An ignore needs a CONSTRAINTS.md Exceptions row.
unmaintained = "all"
yanked = "deny"
ignore = [
{IGNORE_LINE}]

[licenses]
allow = [
    "Apache-2.0",
    "MIT",
]
confidence-threshold = 0.9

[bans]
wildcards = "deny"
features = [
    {{ crate = "lzma-rust2", deny = ["optimization"] }},
]
deny = [
    # cli-core: every module builds on it.
    {{ crate = "sb-cli-core", wrappers = ["sb", "sb-term-ui"] }},
    {{ crate = "sb-docker", wrappers = ["sb"] }},
]

[sources]
unknown-git = "deny"
""",
}

ROOT = "Cargo.toml"
ROOT_TOML: dict[str, str] = {
    ROOT: """[workspace]
members = ["crates/*"]

[workspace.dependencies]
anyhow = "1"

[workspace.lints.rust]
unsafe_code = "forbid"
missing_debug_implementations = "warn"

[workspace.lints.clippy]
pedantic = { level = "warn", priority = -1 }
allow_attributes = "deny"
todo = "deny"

[profile.production]
inherits = "release"
""",
}

CRATE = "crates/exec/Cargo.toml"
CRATE_TOML: dict[str, str] = {
    CRATE: """[package]
name = "sb-exec"

[dependencies]
anyhow.workspace = true

[lints]
workspace = true
""",
}

TOOLCHAIN = "rust-toolchain.toml"
TOOLCHAIN_TOML: dict[str, str] = {
    TOOLCHAIN: """[toolchain]
channel = "1.99.1"
components = ["clippy", "rustfmt", "llvm-tools"]
targets = ["x86_64-unknown-linux-gnu"]
""",
}

ZIZMOR = ".github/zizmor.yml"
LINTER_CONFIGS: dict[str, str] = {
    ZIZMOR: (
        "# Why each policy is here.\n"
        "rules:\n"
        "  unpinned-uses:\n"
        "    config:\n"
        "      policies:\n"
        '        "saltyorg/*": ref-pin\n'
        '        "*": hash-pin\n'
    ),
}

COMPARE = "crates/journal/tests/compare.sh"
TEST_SCRIPTS: dict[str, str] = {
    COMPARE: """#!/usr/bin/env bash
set -euo pipefail
# The default variant's pread counts may not exceed these.
PREADS_TAIL_MAX=1728
PREADS_BACK_MAX=2417
max_tail=$PREADS_TAIL_MAX
bad() { echo "FAIL $1"; status=1; }
[ "$preads" -le "$max_tail" ] || bad "tail: $preads preads"
""",
    "crates/journal/tests/seeds.sh": "#!/usr/bin/env bash\necho seeds\n",
}

GUARD = "scripts/floor-guard.py"
GUARD_PY: dict[str, str] = {
    GUARD: """# floor-guard.py: diff-scoped enforcement of the CONSTRAINTS.md floor.
import re
STUBS = re.compile(r"\\btodo!\\s*\\(|\\bTODO\\b")
SKIPS = re.compile(r"#\\[\\s*ignore\\b")
for path, text in added:
    if STUBS.search(text):
        flag("unfinished-work", path, text)
    if SKIPS.search(text):
        flag("test-made-easier", path, text)
""",
}

MESSAGES = "scripts/check-commit-messages.sh"
MESSAGES_SH: dict[str, str] = {
    MESSAGES: """#!/usr/bin/env bash
# Fails if any commit breaks the commit message rules.
set -euo pipefail
pattern='^(feat|fix|docs)(\\([a-z0-9-]+\\))?!?: [^A-Z ](.{0,98}[^.])?$'
status=0
if ! [[ "$subject" =~ $pattern ]]; then status=1; fi
if ! grep -qE '^Review: .+' <<<"$body"; then
  echo "Missing 'Review:' line: $sha"
  status=1
fi
exit $status
""",
}

LIB = "crates/exec/src/lib.rs"
LIB_RS: dict[str, str] = {
    LIB: """pub fn add(a: u32, b: u32) -> u32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds() {
        assert_eq!(add(1, 2), 3);
    }
}
""",
}

CLI = "crates/sb/tests/version.rs"
CLI_RS: dict[str, str] = {
    CLI: """use assert_cmd::Command;

#[test]
fn version_runs() {
    Command::cargo_bin("sb")
        .unwrap()
        .arg("version")
        .assert()
        .success()
        .code(0)
        .stdout(predicates::str::contains("sb"))
        .stderr("");
}

#[test]
fn bad_flag_fails() {
    Command::cargo_bin("sb").unwrap().arg("--bad").assert().failure();
    Command::cargo_bin("sb")
        .unwrap()
        .arg("--worse")
        .assert()
        .failure();
}
""",
}

RUN = "crates/exec/src/run.rs"
RUN_RS: dict[str, str] = {
    RUN: """use std::process::{Command, Stdio};

pub fn run(r: &Runner) -> std::io::Result<bool> {
    r.step("start")
        .failure("Docker container start");
    let status = Command::new("true")
        .stdout(Stdio::piped())
        .stderr(std::process::Stdio::null())
        .status()?;
    Ok(status.success())
}
""",
}

SPAWN = "crates/sb/tests/spawn.rs"
STDIN = "        .stdin(Stdio::null())\n"
SPAWN_RS: dict[str, str] = {
    SPAWN: """use std::process::{Command, Stdio};

#[test]
fn runs() {
    let mut child = Command::new("true")
        .arg("x")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    assert!(child.wait().unwrap().success());
}
""",
}

CONS = "CONSTRAINTS.md"
CONTINUATION = "  removed from code that stays, without a reason in the commit message."
CONSTRAINTS_MD: dict[str, str] = {
    CONS: f"""# Constraints

## Floor (always enforced)

- Formatting is rustfmt's; clippy and rustc warnings are errors.
- No test made easier: no new `#[ignore]`, no deleted test, no assertion
{CONTINUATION}

## Enforced with numbers

| Dimension | Rule | Checked by |
|---|---|---|
| Coverage | Changed lines ≥ 90% covered | diff-cover 9 |
| Binary size | Production binary ≤ 45 MB | stat |

## Notes

- Last reviewed by the maintainer, after
  an interview.
""",
}

FLOOR_MD: dict[str, str] = {
    CONS: f"""# Constraints

## Floor (always enforced)

- Formatting is rustfmt's; clippy and rustc warnings are errors.
- Strict: tests always run.
- No test made easier: no new `#[ignore]`, no deleted test, no assertion
{CONTINUATION}

## Enforced with numbers

| Dimension | Rule | Checked by |
|---|---|---|
| Tests | All pass | cargo test |
""",
}


def _hand_skip(cond: str) -> str:
    return f"        if {cond} {{\n            return;\n        }}\n"


class CheckShRulesTest(GuardTestCase):
    def test_minimum_threshold(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 "),
            f"threshold-loosened {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=95 "),
        )

    def test_maximum_threshold(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "=45711520", "=55711520"),
            f"threshold-loosened {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "=45711520", "=35711520"),
        )

    def test_removed_or_non_numeric_threshold(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "COVERAGE_MIN=90       # % of changed lines covered\n",
                "",
            ),
            f"threshold-removed {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=${COVERAGE:-0} "
            ),
            f"threshold-changed {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "# % of changed lines covered",
                "# percent of changed lines",
            ),
        )

    def test_dropped_deny_warnings_and_reindent(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, " -- -D warnings", ""),
            [f"lint-weakened {CHECK}", f"gate-line-removed {CHECK}"],
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "-D warnings", "-W warnings"),
            [f"lint-weakened {CHECK}", f"gate-line-removed {CHECK}"],
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "  cargo clippy", "    cargo clippy"),
        )

    def test_allow_flags_on_cargo_lines(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, " -D warnings", " -D warnings -A clippy::pedantic"
            ),
            [f"lint-weakened {CHECK}", f"gate-line-removed {CHECK}"],
        )
        for old, new in [
            (" -D warnings", " -Dwarnings -Aclippy::pedantic"),
            (" -D warnings", " -D warnings --allow clippy::pedantic"),
            (" -D warnings", " -D warnings --allow=clippy::pedantic"),
            (" -D warnings", " --warn warnings"),
            (" -D warnings", " --force-warn=warnings"),
            ("  cargo clippy", '  RUSTFLAGS="-A warnings" cargo clippy'),
            ("  cargo clippy", "  RUSTFLAGS=-Awarnings cargo clippy"),
        ]:
            self.assert_flags(
                CHECK_SH,
                edit_file(CHECK_SH, CHECK, old, new),
                [f"lint-weakened {CHECK}", f"gate-line-removed {CHECK}"],
            )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "fast() {",
                "fast() {\n  cargo build --quiet -- --allow warnings",
            ),
            f"lint-weakened {CHECK}",
        )
        self.assert_reports(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, " -D warnings", " --deny warnings"),
            f"gate-line-removed {CHECK}",
        )
        self.assert_reports(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, " -D warnings", " -D warnings # not -A clippy::all"
            ),
            f"gate-line-removed {CHECK}",
        )
        self.assert_reports(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, " -D warnings", " -D warnings -D clippy::pedantic"
            ),
            f"gate-line-removed {CHECK}",
        )
        self.assert_reports(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "--quiet -- -D warnings",
                "--quiet \\\n    -- -D warnings",
            ),
            f"gate-line-removed {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "step() {", "declare -A seen=()\nstep() {"),
        )

    def test_mutation_testers_entries(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "for c in",
                'MUTATION_TESTERS[sb-exec]="sb-docker"\nfor c in',
            ),
            f"mutation-scope-narrowed {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "for c in",
                "# Add a crate when its tests reach a listed one.\nfor c in",
            ),
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "for c in",
                'MUTATION_TESTERS+=([sb-exec]="sb-docker")\nfor c in',
            ),
            f"mutation-scope-narrowed {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "declare -A MUTATION_TESTERS=()",
                'declare -A MUTATION_TESTERS=( [sb-exec]="sb-docker" )',
            ),
            [f"mutation-scope-narrowed {CHECK}", f"gate-line-removed {CHECK}"],
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "for c in",
                '# e.g. MUTATION_TESTERS[sb-foo]="sb-bar"\nfor c in',
            ),
        )
        entry = 'MUTATION_TESTERS[sb-journal]="sb-host"'
        self.assert_reports(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, entry, 'MUTATION_TESTERS[sb-journal]="sb-host sb"'
            ),
            f"gate-line-removed {CHECK}",
        )
        two = {
            CHECK: CHECK_SH[CHECK].replace(
                entry, 'MUTATION_TESTERS[sb-journal]="sb-host sb"'
            )
        }
        self.assert_flags(
            two,
            edit_file(two, CHECK, '"sb-host sb"', '"sb-host"'),
            [f"mutation-scope-narrowed {CHECK}", f"gate-line-removed {CHECK}"],
        )

    def test_removed_and_added_steps(self) -> None:
        self.assert_reports(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                '  step "floor guard"\n  python3 scripts/floor-guard.py --base "$base"\n',
                "",
            ),
            [f"gate-line-removed {CHECK}", f"gate-line-removed {CHECK}"],
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                '  step "floor guard"',
                '  step "format"\n  cargo fmt --check\n  step "floor guard"',
            ),
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "set -euo pipefail\n# Thresholds: keep in step with CONSTRAINTS.md.\n",
                "\nset -euo pipefail\n",
            ),
        )

    def test_threshold_reassigned_and_trailing_code(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "step() {", "COVERAGE_MIN=0\nstep() {"),
            f"threshold-reassigned {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "step() {",
                "COVERAGE_MIN=$((COVERAGE_MIN - 80))\nstep() {",
            ),
            f"threshold-reassigned {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=95\nCOVERAGE_MIN=1 "
            ),
            f"threshold-reassigned {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "step() {", "STARTUP_MAX_MS=10\nstep() {"),
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=95 COVERAGE_MIN=1 "
            ),
            f"threshold-changed {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "COVERAGE_MIN=90 ",
                "COVERAGE_MIN=95 && COVERAGE_MIN=1 ",
            ),
            f"threshold-changed {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            edit_file(
                CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=90 COVERAGE_MIN=1 "
            ),
            f"threshold-changed {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(
                CHECK_SH,
                CHECK,
                "COVERAGE_MIN=90       # % of changed",
                "COVERAGE_MIN=95 # percent of changed",
            ),
        )
        for prefix in ("readonly ", "declare -r ", "export "):
            declared = {
                CHECK: CHECK_SH[CHECK].replace(
                    "COVERAGE_MIN=90 ", f"{prefix}COVERAGE_MIN=90 "
                )
            }
            self.assert_flags(
                declared,
                edit_file(declared, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 "),
                f"threshold-loosened {CHECK}",
            )
            self.assert_clean(
                declared,
                edit_file(declared, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=95 "),
            )

    def test_threshold_arithmetic_reassignment(self) -> None:
        for line in (
            "(( COVERAGE_MIN = 0 ))",
            "((COVERAGE_MIN-=80))",
            'let "COVERAGE_MIN = 0"',
            "read -r COVERAGE_MIN <<<0",
            "printf -v COVERAGE_MIN 0",
        ):
            self.assert_flags(
                CHECK_SH,
                add_line(CHECK_SH, CHECK, "step() {", line),
                f"threshold-reassigned {CHECK}",
            )
        for line in (
            "((size <= SIZE_MAX_BYTES))",
            '(( COVERAGE_MIN == 90 )) || echo "changed"',
            "(( STARTUP_MAX_MS = 10 ))",
        ):
            self.assert_clean(CHECK_SH, add_line(CHECK_SH, CHECK, "step() {", line))

    def test_disabling_lines(self) -> None:
        for bad, good in [
            ("exit 0", "exit 2"),
            ("  return 0", '  return "$rc"'),
            ("  [[ -n $base ]] || return", "  [[ -n $base ]] || return 1"),
            ("  if false; then echo; fi", "  if [[ -n $base ]]; then echo; fi"),
            ("set +e", "set -o errtrace"),
            ("  cargo fmt --check || true", "  cargo fmt --check"),
            ("  cargo fmt --check || :", "  cargo fmt --check || exit 1"),
            ("  : <<'OFF'", '  grep -q main <<<"$base"'),
            ("  export RUSTFLAGS=--cap-lints=allow", "  export RUSTFLAGS=-Dwarnings"),
        ]:
            self.assert_flags(
                CHECK_SH,
                add_line(CHECK_SH, CHECK, '  step "floor guard"', bad),
                f"check-disabled {CHECK}",
            )
            self.assert_clean(
                CHECK_SH,
                add_line(CHECK_SH, CHECK, '  step "floor guard"', good),
            )

    def test_moved_disablers_and_bare_exit(self) -> None:
        cleanup = {CHECK: CHECK_SH[CHECK] + 'rm -f "$tmp" || true\necho done\n'}
        self.assert_flags(
            cleanup,
            {CHECK: CHECK_SH[CHECK] + 'echo done\n  rm -f "$tmp" || true\n'},
            f"check-disabled {CHECK}",
        )
        skipping = {
            CHECK: CHECK_SH[CHECK].replace(
                "declare -A",
                "task() {\n  if [[ -z $base ]]; then\n    return\n  fi\n  cargo test\n}\ndeclare -A",
            )
        }
        moved = {
            CHECK: skipping[CHECK]
            .replace("    return\n", "")
            .replace("task() {\n", "task() {\n  return\n")
        }
        self.assert_flags(skipping, moved, f"check-disabled {CHECK}")
        self.assert_flags(
            skipping,
            {CHECK: moved[CHECK].replace("fast() {\n", "fast() {\n  return\n")},
            [f"check-disabled {CHECK}", f"check-disabled {CHECK}"],
        )
        self.assert_flags(
            CHECK_SH,
            add_line(CHECK_SH, CHECK, '  step "floor guard"', "  true; exit"),
            f"check-disabled {CHECK}",
        )
        self.assert_flags(
            CHECK_SH,
            add_line(CHECK_SH, CHECK, '  step "floor guard"', "  exit # done"),
            f"check-disabled {CHECK}",
        )
        self.assert_clean(
            CHECK_SH,
            add_line(
                CHECK_SH,
                CHECK,
                '  step "floor guard"',
                '  [[ -n $base ]] || exit "$rc"',
            ),
        )
        self.assert_clean(
            CHECK_SH,
            add_line(
                CHECK_SH,
                CHECK,
                '  step "floor guard"',
                "  # exit 0 here would hide every later step || true",
            ),
        )


class DenyTomlRulesTest(GuardTestCase):
    def test_advisory_ignore(self) -> None:
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                IGNORE_LINE,
                IGNORE_LINE
                + '    { id = "RUSTSEC-2024-0320", reason = "yaml-rust" },\n',
            ),
            f"advisory-ignored {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML, DENY, IGNORE_LINE, IGNORE_LINE + '    "RUSTSEC-2024-0320",\n'
            ),
            f"advisory-ignored {DENY}",
            commit=True,
        )
        self.assert_clean(DENY_TOML, edit_file(DENY_TOML, DENY, IGNORE_LINE, ""))
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                IGNORE_LINE,
                "    # E1 expires in January.\n" + IGNORE_LINE,
            ),
        )

    def test_wrappers_licences_and_delete(self) -> None:
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML, DENY, 'wrappers = ["sb"] }', 'wrappers = ["sb", "sb-exec"] }'
            ),
            f"wrappers-widened {DENY}",
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                'wrappers = ["sb", "sb-term-ui"] }',
                'wrappers = ["sb"] }',
            ),
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML, DENY, '    { crate = "sb-docker", wrappers = ["sb"] },\n', ""
            ),
            f"wrappers-widened {DENY}",
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                '    { crate = "sb-docker"',
                '    { crate = "sb-host", wrappers = ["sb"] },\n    { crate = "sb-docker"',
            ),
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(DENY_TOML, DENY, '    "MIT",\n', '    "MIT",\n    "MPL-2.0",\n'),
            f"licence-added {DENY}",
        )
        self.assert_clean(DENY_TOML, edit_file(DENY_TOML, DENY, '    "MIT",\n', ""))
        self.assert_flags(DENY_TOML, {DENY: None}, f"gate-file-deleted {DENY}")

    def test_settings_skips_quoted_and_multiline_wrappers(self) -> None:
        for old, new in [
            ('unmaintained = "all"', 'unmaintained = "none"'),
            ('yanked = "deny"', 'yanked = "allow"'),
            ("confidence-threshold = 0.9", "confidence-threshold = 0.1"),
            ('wildcards = "deny"', 'wildcards = "allow"'),
            ('unknown-git = "deny"', 'unknown-git = "allow"'),
            ('yanked = "deny"\n', ""),
            ('    { crate = "lzma-rust2", deny = ["optimization"] },\n', ""),
        ]:
            self.assert_flags(
                DENY_TOML,
                edit_file(DENY_TOML, DENY, old, new),
                f"deny-setting-changed {DENY}",
            )
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                'wildcards = "deny"\n',
                'wildcards = "deny"\nallow-wildcard-paths = true\n',
            ),
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                '    { crate = "lzma-rust2"',
                '    { crate = "ring", deny = ["std"] },\n    { crate = "lzma-rust2"',
            ),
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(DENY_TOML, DENY, 'yanked = "deny"', 'yanked = "deny" # always'),
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                'wildcards = "deny"\n',
                'wildcards = "deny"\nskip = [{ crate = "x" }]\n',
            ),
            f"ban-skipped {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                'wildcards = "deny"\n',
                'wildcards = "deny"\nskip-tree = [{ crate = "x" }]\n',
            ),
            f"ban-skipped {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                "[bans]\n",
                "[licenses.private]\nignore = true\n\n[bans]\n",
            ),
            f"licence-ignored {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                "[bans]\n",
                '[[licenses.exceptions]]\nallow = ["MPL-2.0"]\ncrate = "x"\n\n[bans]\n',
            ),
            f"licence-added {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                "confidence-threshold",
                'exceptions = [\n    { allow = ["MPL-2.0"], crate = "x" },\n]\nconfidence-threshold',
            ),
            f"licence-added {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                "ignore = [\n",
                '"ignore" = [\n    "RUSTSEC-2099-0001",\n',
            ),
            f"advisory-ignored {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            {
                DENY: DENY_TOML[DENY]
                .replace("[advisories]", '["advisories"]')
                .replace(IGNORE_LINE, IGNORE_LINE + "    'RUSTSEC-2099-0001',\n")
            },
            f"advisory-ignored {DENY}",
        )
        self.assert_clean(
            DENY_TOML, edit_file(DENY_TOML, DENY, "[advisories]", "['advisories']")
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(DENY_TOML, DENY, '    "MIT",\n', '    "MIT", # permissive\n'),
        )
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                '    "Apache-2.0",\n    "MIT",\n',
                '    "MIT",\n    "Apache-2.0",\n',
            ),
        )
        entry = '{ crate = "sb-docker", wrappers = ["sb"] },'
        self.assert_clean(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                entry,
                "{ crate = \"sb-docker\", wrappers = [\n        'sb',\n    ] },",
            ),
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                entry,
                '{ crate = "sb-docker", wrappers = [\n        "sb",\n        "sb-exec",\n    ] },',
            ),
            f"wrappers-widened {DENY}",
        )
        self.assert_flags(
            DENY_TOML,
            edit_file(
                DENY_TOML,
                DENY,
                "    " + entry,
                '    { crate = "sb-docker", wrappers = ["sb", "sb-exec"] },\n    '
                + entry,
            ),
            f"wrappers-widened {DENY}",
        )


class ManifestToolchainAndConfigRulesTest(GuardTestCase):
    def test_root_cargo_toml_lints(self) -> None:
        self.assert_flags(
            ROOT_TOML,
            edit_file(
                ROOT_TOML, ROOT, 'todo = "deny"\n', 'todo = "deny"\nall = "allow"\n'
            ),
            f"lint-weakened {ROOT}",
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'todo = "deny"', 'todo = "warn"'),
            f"lint-weakened {ROOT}",
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(
                ROOT_TOML, ROOT, 'unsafe_code = "forbid"', 'unsafe_code = "deny"'
            ),
            f"lint-weakened {ROOT}",
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'level = "warn"', 'level = "allow"'),
            f"lint-weakened {ROOT}",
        )
        self.assert_clean(
            ROOT_TOML,
            edit_file(
                ROOT_TOML,
                ROOT,
                'missing_debug_implementations = "warn"',
                'missing_debug_implementations = "deny"',
            ),
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'allow_attributes = "deny"\n', ""),
            f"lint-removed {ROOT}",
        )
        self.assert_clean(
            ROOT_TOML,
            edit_file(
                ROOT_TOML,
                ROOT,
                'todo = "deny"\n',
                'todo = "deny"\ndbg_macro = "deny"\n',
            ),
        )
        self.assert_clean(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'anyhow = "1"\n', 'anyhow = "1"\nserde = "1"\n'),
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(
                ROOT_TOML, ROOT, 'todo = "deny"\n', "todo = \"deny\"\nall = 'allow'\n"
            ),
            f"lint-weakened {ROOT}",
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'todo = "deny"', "todo = 'allow'"),
            f"lint-weakened {ROOT}",
        )
        self.assert_clean(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'todo = "deny"', "todo = 'deny' # no stubs"),
        )

    def test_crate_cargo_toml_lints(self) -> None:
        self.assert_flags(
            CRATE_TOML,
            edit_file(CRATE_TOML, CRATE, "\n[lints]\nworkspace = true\n", ""),
            f"lint-removed {CRATE}",
        )
        self.assert_flags(
            CRATE_TOML,
            edit_file(
                CRATE_TOML,
                CRATE,
                "[lints]\nworkspace = true\n",
                "[lints]\nworkspace = false\n",
            ),
            f"lint-weakened {CRATE}",
        )
        self.assert_clean(
            CRATE_TOML,
            edit_file(
                CRATE_TOML,
                CRATE,
                "anyhow.workspace = true\n",
                "anyhow.workspace = true\nserde.workspace = true\n",
            ),
        )
        self.assert_flags(
            CRATE_TOML,
            edit_file(
                CRATE_TOML,
                CRATE,
                "[lints]\nworkspace = true\n",
                '[lints.clippy]\ntoo_many_lines = "allow"\n',
            ),
            [f"lint-removed {CRATE}", f"lint-weakened {CRATE}"],
        )
        self.assert_clean(CRATE_TOML, {CRATE: None})

    def test_rust_toolchain(self) -> None:
        self.assert_flags(
            TOOLCHAIN_TOML,
            edit_file(TOOLCHAIN_TOML, TOOLCHAIN, '"1.99.1"', '"stable"'),
            f"toolchain-changed {TOOLCHAIN}",
        )
        self.assert_clean(
            TOOLCHAIN_TOML,
            edit_file(
                TOOLCHAIN_TOML,
                TOOLCHAIN,
                '"x86_64-unknown-linux-gnu"',
                '"x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"',
            ),
        )
        self.assert_flags(
            TOOLCHAIN_TOML,
            edit_file(TOOLCHAIN_TOML, TOOLCHAIN, '"clippy", ', ""),
            f"toolchain-changed {TOOLCHAIN}",
        )
        self.assert_flags(
            TOOLCHAIN_TOML, {TOOLCHAIN: None}, f"gate-file-deleted {TOOLCHAIN}"
        )
        self.assert_clean(
            TOOLCHAIN_TOML,
            edit_file(
                TOOLCHAIN_TOML, TOOLCHAIN, '"llvm-tools"', '"llvm-tools", "rust-src"'
            ),
        )

    def test_tool_configs_and_clippy_and_nextest(self) -> None:
        for cfg in (
            ".cargo/mutants.toml",
            "clippy.toml",
            ".gitleaksignore",
            ".cargo/config.toml",
            ".config/nextest.toml",
        ):
            self.assert_flags(
                {}, {cfg: 'exclude = "everything"\n'}, f"tool-config-added {cfg}"
            )
            self.assert_flags({}, {cfg: ""}, f"tool-config-added {cfg}", commit=True)

        for cfg in (
            ".cargo/config",
            ".clippy.toml",
            ".gitleaks.toml",
            "rust-toolchain",
            "crates/exec/clippy.toml",
            "crates/exec/.clippy.toml",
            "crates/exec/.gitattributes",
        ):
            self.assert_flags({}, {cfg: "stable\n"}, f"tool-config-added {cfg}")

        self.assert_clean(
            {},
            {
                "tools/tui/clippy.toml": 'msrv = "1.99"\n',
                "docs/rust-toolchain": "notes\n",
            },
        )

        clippy_cfg = {"clippy.toml": '# clippy configuration\nmsrv = "1.99"\n'}
        self.assert_flags(
            clippy_cfg,
            edit_file(
                clippy_cfg,
                "clippy.toml",
                "msrv",
                "too-many-lines-threshold = 500\nmsrv",
            ),
            "tool-config-changed clippy.toml",
        )
        self.assert_flags(
            clippy_cfg,
            edit_file(
                clippy_cfg,
                "clippy.toml",
                "msrv",
                "too-many-lines-threshold = 500\n# why\ntoo-many-arguments-threshold = 20\nmsrv",
            ),
            ["tool-config-changed clippy.toml", "tool-config-changed clippy.toml"],
        )
        self.assert_clean(
            clippy_cfg, edit_file(clippy_cfg, "clippy.toml", 'msrv = "1.99"\n', "")
        )
        self.assert_clean(
            clippy_cfg,
            edit_file(
                clippy_cfg,
                "clippy.toml",
                "# clippy",
                "# Why each setting is here.\n# clippy",
            ),
        )
        self.assert_clean(
            {}, {".cargo/notes.md": "notes\n", "docs/clippy.toml.md": "notes\n"}
        )

        disallowed = {
            "clippy.toml": (
                '# Why.\nmsrv = "1.99"\ndisallowed-methods = [\n'
                '  { path = "std::process::Command::new", reason = "sb-exec" },\n'
                '  { path = "tokio::process::Command::new", reason = "sb-exec" },\n]\n'
            )
        }
        self.assert_flags(
            disallowed,
            edit_file(
                disallowed,
                "clippy.toml",
                '  { path = "tokio::process::Command::new", reason = "sb-exec" },\n',
                "",
            ),
            "clippy-rule-removed clippy.toml",
        )
        self.assert_flags(
            disallowed,
            edit_file(
                disallowed,
                "clippy.toml",
                "disallowed-methods = [\n"
                '  { path = "std::process::Command::new", reason = "sb-exec" },\n'
                '  { path = "tokio::process::Command::new", reason = "sb-exec" },\n]\n',
                "",
            ),
            ["clippy-rule-removed clippy.toml"] * 3,
        )
        self.assert_flags(
            disallowed, {"clippy.toml": None}, "gate-file-deleted clippy.toml"
        )
        self.assert_clean(
            disallowed, edit_file(disallowed, "clippy.toml", 'msrv = "1.99"\n', "")
        )
        self.assert_clean(
            disallowed, edit_file(disallowed, "clippy.toml", "# Why.\n", "")
        )

        nextest = ".config/nextest.toml"
        nextest_cfg = {
            nextest: '[profile.mutants]\nslow-timeout = { period = "30s", terminate-after = 2 }\n'
        }
        self.assert_flags(
            nextest_cfg,
            edit_file(
                nextest_cfg, nextest, "terminate-after = 2", "terminate-after = 1"
            ),
            f"tool-config-changed {nextest}",
        )
        self.assert_flags(
            nextest_cfg,
            edit_file(nextest_cfg, nextest, " }", ', on-timeout = "pass" }'),
            f"tool-config-changed {nextest}",
        )
        self.assert_clean(
            nextest_cfg, edit_file(nextest_cfg, nextest, "[profile", "# Why.\n[profile")
        )

    def test_zizmor_configs_and_ignores(self) -> None:
        self.assert_flags(
            LINTER_CONFIGS,
            edit_file(LINTER_CONFIGS, ZIZMOR, '"*": hash-pin', '"*": ref-pin'),
            [f"linter-config-changed {ZIZMOR}", f"linter-config-changed {ZIZMOR}"],
        )
        self.assert_flags(
            LINTER_CONFIGS,
            edit_file(LINTER_CONFIGS, ZIZMOR, '        "*": hash-pin\n', ""),
            f"linter-config-changed {ZIZMOR}",
        )
        self.assert_flags(
            LINTER_CONFIGS,
            edit_file(
                LINTER_CONFIGS,
                ZIZMOR,
                "rules:\n",
                "rules:\n  template-injection:\n    disable: true\n",
            ),
            [f"linter-config-changed {ZIZMOR}", f"linter-config-changed {ZIZMOR}"],
            commit=True,
        )
        self.assert_clean(
            LINTER_CONFIGS,
            edit_file(
                LINTER_CONFIGS,
                ZIZMOR,
                "# Why each policy is here.\n",
                "# Why each policy is here,\n# with its source.\n",
            ),
        )
        for cfg in (ZIZMOR, ".github/zizmor.yaml", "zizmor.yml", "zizmor.yaml"):
            self.assert_flags({}, {cfg: "rules: {}\n"}, f"linter-config-changed {cfg}")
            self.assert_flags(
                {},
                {cfg: "# comments only\n"},
                f"linter-config-changed {cfg}",
                commit=True,
            )
            self.assert_flags(
                {cfg: "rules: {}\n"}, {cfg: None}, f"linter-config-changed {cfg}"
            )
        self.assert_clean(
            {},
            {
                "docs/zizmor.yml": "rules: {}\n",
                ".github/workflows/zizmor.yaml": "on: push\n",
            },
        )

        workflow = ".github/workflows/ci.yml"
        action = ".github/actions/update/action.yml"
        files = {
            workflow: "jobs:\n  a:\n    steps:\n      - name: Build # zizmor: ignore[artipacked]\n        run: make\n",
            action: "runs:\n  using: composite\n",
        }
        self.assert_flags(
            files,
            edit_file(
                files,
                workflow,
                "        run: make\n",
                "        # zizmor: ignore[template-injection]\n        run: make\n",
            ),
            f"zizmor-ignore-added {workflow}",
        )
        self.assert_flags(
            files,
            edit_file(
                files,
                workflow,
                "ignore[artipacked]",
                "ignore[artipacked,ref-confusion]",
            ),
            f"zizmor-ignore-added {workflow}",
        )
        self.assert_flags(
            files,
            edit_file(
                files,
                action,
                "composite\n",
                "composite # zizmor :  ignore[unpinned-uses]\n",
            ),
            f"zizmor-ignore-added {action}",
            commit=True,
        )
        self.assert_flags(
            {}, {workflow: files[workflow]}, f"zizmor-ignore-added {workflow}"
        )
        self.assert_flags(
            files,
            edit_file(
                files,
                workflow,
                " # zizmor: ignore[artipacked]\n        run: make\n",
                "\n        run: make # zizmor: ignore[artipacked]\n",
            ),
            f"zizmor-ignore-added {workflow}",
        )
        self.assert_clean(
            files, edit_file(files, workflow, " # zizmor: ignore[artipacked]", "")
        )
        self.assert_clean(
            files,
            edit_file(
                files, workflow, "        run: make\n", "        run: make test\n"
            ),
        )
        self.assert_clean(
            {}, {"docs/notes.md": "a `# zizmor: ignore[artipacked]` comment\n"}
        )


class TestScriptsAndGuardScriptsRulesTest(GuardTestCase):
    def test_shell_test_scripts(self) -> None:
        self.assert_flags(
            TEST_SCRIPTS,
            edit_file(
                TEST_SCRIPTS, COMPARE, "PREADS_TAIL_MAX=1728", "PREADS_TAIL_MAX=1900"
            ),
            f"threshold-loosened {COMPARE}",
        )
        self.assert_clean(
            TEST_SCRIPTS,
            edit_file(
                TEST_SCRIPTS, COMPARE, "PREADS_BACK_MAX=2417", "PREADS_BACK_MAX=2400"
            ),
        )
        self.assert_flags(
            TEST_SCRIPTS,
            {"crates/journal/tests/seeds.sh": None},
            "gate-file-deleted crates/journal/tests/seeds.sh",
        )
        self.assert_clean(
            TEST_SCRIPTS,
            {"crates/journal/tests/paging.sh": "#!/usr/bin/env bash\necho paging\n"},
        )
        self.assert_clean(
            TEST_SCRIPTS,
            edit_file(
                TEST_SCRIPTS,
                COMPARE,
                'bad "tail: $preads preads"',
                'bad "tail: $preads preads, at most $max_tail"',
            ),
        )
        self.assert_flags(
            TEST_SCRIPTS,
            edit_file(
                TEST_SCRIPTS, COMPARE, "max_tail=", "PREADS_TAIL_MAX=999999\nmax_tail="
            ),
            f"threshold-reassigned {COMPARE}",
        )

    def test_expected_failure_entries(self) -> None:
        for entry in (
            "expected_failure follow-H1 32 racy the follow count",
            "  expected_failure follow-N1 32 racy count",
            "expected_failure config-T2 41 always anchors",
            'expected_failure() { echo "expected: $*"; }',
            "EXPECTED_FAILURES=(",
            'expected_failures() { cat "$list"; }',
            '[ -n "$CI" ] && expected_failure follow-H1 32 racy count',
            "command expected_failure follow-H1 32 racy count",
            'if ! expected_failure "follow-H1" "Task 32" racy count; then',
            "expected_failure follow-H1 32",
            "xf=expected_failure",
        ):
            self.assert_flags(
                TEST_SCRIPTS,
                edit_file(TEST_SCRIPTS, COMPARE, "bad() {", entry + "\nbad() {"),
                f"expected-failure-added {COMPARE}",
            )
        self.assert_flags(
            TEST_SCRIPTS,
            {
                "crates/journal/tests/paging.sh": "#!/usr/bin/env bash\nexpected_failure page-H1 32 always the tail\n"
            },
            "expected-failure-added crates/journal/tests/paging.sh",
        )
        for line in (
            "# Named expected failures (tasks/plan.md) go below.",
            'echo "expected failures: $n"',
            'bad "sd-h264 always decodes"',
            "known follow-H1 racy",
            'note "$(expected_failure_count) entries"',
            "# expected_failure follow-H1 32 racy the follow count",
        ):
            self.assert_clean(
                TEST_SCRIPTS,
                edit_file(TEST_SCRIPTS, COMPARE, "bad() {", line + "\nbad() {"),
            )

    def test_test_scripts_disablers(self) -> None:
        self.assert_flags(
            TEST_SCRIPTS,
            add_line(TEST_SCRIPTS, COMPARE, "bad() {", "exit 0"),
            f"check-disabled {COMPARE}",
        )
        self.assert_clean(
            TEST_SCRIPTS,
            add_line(
                TEST_SCRIPTS,
                COMPARE,
                "bad() {",
                'trap cleanup EXIT; [ -n "$1" ] || exit',
            ),
        )
        for line in (
            'docker rm -f "$c" >/dev/null 2>&1 || true',
            'rm -f "$tmp" || :',
            '  [ -n "$1" ] || return',
            "  return 0",
        ):
            self.assert_clean(
                TEST_SCRIPTS, add_line(TEST_SCRIPTS, COMPARE, "bad() {", line)
            )
        for line in (
            "if false; then",
            "set +e",
            ": <<'OFF'",
            "export RUSTFLAGS=--cap-lints=allow",
        ):
            self.assert_flags(
                TEST_SCRIPTS,
                add_line(TEST_SCRIPTS, COMPARE, "bad() {", line),
                f"check-disabled {COMPARE}",
            )

    def test_floor_guard_py_rules(self) -> None:
        self.assert_reports(
            GUARD_PY,
            edit_file(
                GUARD_PY,
                GUARD,
                '    if SKIPS.search(text):\n        flag("test-made-easier", path, text)\n',
                "",
            ),
            [f"gate-line-removed {GUARD}", f"gate-line-removed {GUARD}"],
        )
        self.assert_clean(
            GUARD_PY,
            edit_file(
                GUARD_PY,
                GUARD,
                '        flag("test-made-easier", path, text)\n',
                '        flag("test-made-easier", path, text)\n    if "dbg!" in text:\n        flag("unfinished-work", path, text)\n',
            ),
        )
        self.assert_reports(
            GUARD_PY,
            edit_file(GUARD_PY, GUARD, '|\\bTODO\\b")', '")'),
            f"gate-line-removed {GUARD}",
        )
        self.assert_clean(
            GUARD_PY,
            edit_file(
                GUARD_PY, GUARD, "SKIPS =", 'EMPTY = re.compile(r"\\{\\s*\\}")\nSKIPS ='
            ),
        )
        self.assert_clean(
            GUARD_PY,
            edit_file(
                GUARD_PY, GUARD, "diff-scoped enforcement", "enforcement, by diff,"
            ),
        )
        self.assert_flags(
            GUARD_PY,
            add_line(
                GUARD_PY,
                GUARD,
                "for path, text",
                'print("floor-guard: clean"); sys.exit(0)',
            ),
            f"check-disabled {GUARD}",
        )
        self.assert_flags(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "os._exit(0)"),
            f"check-disabled {GUARD}",
        )
        self.assert_flags(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "raise SystemExit(0)"),
            f"check-disabled {GUARD}",
        )
        self.assert_flags(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "if False: pass"),
            f"check-disabled {GUARD}",
        )
        self.assert_flags(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "def main():\n    return 0"),
            f"check-disabled {GUARD}",
        )
        self.assert_clean(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "if not added: sys.exit(2)"),
        )
        self.assert_clean(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", "def helper():\n    return 1"),
        )
        self.assert_clean(
            GUARD_PY,
            add_line(GUARD_PY, GUARD, "for path, text", 'SCRIPTS = "crates/*/tests"'),
        )

    def test_check_commit_messages_and_deletes(self) -> None:
        self.assert_reports(
            MESSAGES_SH,
            edit_file(MESSAGES_SH, MESSAGES, "[^A-Z ](.{0,98}[^.])?$", ".*$"),
            f"gate-line-removed {MESSAGES}",
        )
        self.assert_clean(
            MESSAGES_SH,
            edit_file(MESSAGES_SH, MESSAGES, "# Fails if", "# Exits 1 if"),
        )
        self.assert_reports(
            MESSAGES_SH,
            edit_file(
                MESSAGES_SH,
                MESSAGES,
                "  echo \"Missing 'Review:' line: $sha\"\n  status=1\n",
                "  :\n",
            ),
            [f"gate-line-removed {MESSAGES}", f"gate-line-removed {MESSAGES}"],
        )
        self.assert_clean(
            MESSAGES_SH,
            edit_file(
                MESSAGES_SH,
                MESSAGES,
                "exit $status",
                "if ! grep -qE '^Library-check: .+' <<<\"$body\"; then status=1; fi\nexit $status",
            ),
        )
        self.assert_flags(
            MESSAGES_SH,
            add_line(MESSAGES_SH, MESSAGES, "exit $status", "status=0; exit 0"),
            f"check-disabled {MESSAGES}",
        )
        self.assert_flags(
            MESSAGES_SH,
            add_line(
                MESSAGES_SH, MESSAGES, "exit $status", "git log -1 >/dev/null || true"
            ),
            f"check-disabled {MESSAGES}",
        )
        self.assert_flags(
            MESSAGES_SH, {MESSAGES: None}, f"gate-file-deleted {MESSAGES}"
        )
        self.assert_flags(
            GUARD_PY, {GUARD: None}, f"gate-file-deleted {GUARD}", commit=True
        )

        twice = {
            MESSAGES: MESSAGES_SH[MESSAGES].replace(
                "exit $status", "if bad; then\n  status=1\nfi\nexit $status"
            )
        }
        self.assert_reports(
            twice,
            {
                MESSAGES: MESSAGES_SH[MESSAGES].replace(
                    "  echo \"Missing 'Review:' line: $sha\"\n  status=1\n",
                    "    status=1\n",
                )
            },
            [f"gate-line-removed {MESSAGES}"] * 4,
        )

    def test_guard_tests_are_not_gate_files(self) -> None:
        test_file = "scripts/tests/test_floor_guard.py"
        guard_tests = {
            test_file: (
                "import unittest\n"
                "# Each weakening has a clean case beside it.\n"
                "def test_lowered():\n"
                "    flags(check_sh, lowered, 'threshold-loosened')\n"
                "    clean(check_sh, raised)\n"
            )
        }
        self.assert_clean(
            guard_tests,
            edit_file(
                guard_tests,
                test_file,
                "    flags(check_sh, lowered, 'threshold-loosened')\n",
                "",
            ),
        )
        self.assert_clean(guard_tests, {test_file: None})
        self.assert_clean(
            guard_tests,
            {
                test_file: guard_tests[test_file]
                + "def test_exit():\n    flags(check_sh, 'exit 0 || true')\n"
            },
        )


class GitEdgeCasesAndApprovalsTest(GuardTestCase):
    def test_committed_and_large_diffs(self) -> None:
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, " -- -D warnings", ""),
            [f"lint-weakened {CHECK}", f"gate-line-removed {CHECK}"],
            commit=True,
        )
        self.assert_flags(
            ROOT_TOML,
            edit_file(ROOT_TOML, ROOT, 'todo = "deny"', 'todo = "allow"'),
            f"lint-weakened {ROOT}",
            commit=True,
        )
        self.assert_clean(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=95 "),
            commit=True,
        )

        # Paths with non-ASCII letters, spaces, or leading dashes are read as-is.
        cafe_base = {"crates/foo/src/café.rs": "fn f() {}\n"}
        for is_commit in (False, True):
            self.assert_flags(
                cafe_base,
                {"crates/foo/src/café.rs": "fn f() {}\n#[ignore]\nfn g() {}\n"},
                "test-made-easier crates/foo/src/café.rs",
                commit=is_commit,
            )
            self.assert_flags(
                {},
                {"crates/foo/src/naïve.rs": "fn f() { todo!() }\n"},
                "unfinished-work crates/foo/src/naïve.rs",
                commit=is_commit,
            )
            self.assert_flags(
                {},
                {"-v.rs": "fn f() { todo!() }\n"},
                "unfinished-work -v.rs",
                commit=is_commit,
            )
            spaced = run_guard(
                {},
                {"crates/foo/src/a b.rs": "fn f() { todo!() }\n"},
                commit=is_commit,
            )
            self.assertEqual(spaced.status, 1, spaced.output)
            self.assertRegex(
                spaced.output, r"\[unfinished-work\] crates/foo/src/a b\.rs:"
            )
        self.assert_clean({}, {"-v.md": "a note\n", "docs/café.md": "a note\n"})

        big = ("x" * 80 + "\n") * (32 * 1024)
        large: dict[str, str | None] = {"data/large.txt": big}
        self.assert_clean({}, large)
        self.assert_clean({}, large, commit=True)
        self.assert_clean({"data/large.txt": ""}, large)
        self.assert_flags(
            CHECK_SH,
            {
                **large,
                **edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 "),
            },
            f"threshold-loosened {CHECK}",
            commit=True,
        )

    def test_renames_git_config_and_gitattributes(self) -> None:
        def move(files: dict[str, str], src: str, dst: str) -> dict[str, str | None]:
            return {src: None, dst: files[src]}

        self.assert_flags(
            CHECK_SH,
            move(CHECK_SH, CHECK, "scripts/check2.sh"),
            f"gate-file-deleted {CHECK}",
            commit=True,
        )
        self.assert_flags(
            DENY_TOML,
            move(DENY_TOML, DENY, "deny2.toml"),
            f"gate-file-deleted {DENY}",
            commit=True,
        )
        self.assert_flags(
            TOOLCHAIN_TOML,
            move(TOOLCHAIN_TOML, TOOLCHAIN, "rust-toolchain.toml.off"),
            f"gate-file-deleted {TOOLCHAIN}",
            commit=True,
        )
        self.assert_flags(
            TEST_SCRIPTS,
            move(TEST_SCRIPTS, COMPARE, COMPARE + ".off"),
            f"gate-file-deleted {COMPARE}",
            commit=True,
        )
        self.assert_flags(
            CHECK_SH,
            move(CHECK_SH, CHECK, "scripts/check2.sh"),
            f"gate-file-deleted {CHECK}",
            commit=True,
            config={"diff.renames": "copies"},
        )
        self.assert_flags(
            TEST_SCRIPTS,
            {COMPARE: None, "crates/journal2/tests/compare.sh": TEST_SCRIPTS[COMPARE]},
            f"gate-file-deleted {COMPARE}",
            commit=True,
        )
        self.assert_clean(
            CRATE_TOML,
            {CRATE: None, "crates/exec2/Cargo.toml": CRATE_TOML[CRATE]},
            commit=True,
        )

        lowered = edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=10 ")
        for key, value in [
            ("diff.mnemonicPrefix", "true"),
            ("diff.noprefix", "true"),
            ("color.diff", "always"),
            ("color.ui", "always"),
            ("diff.external", "true"),
        ]:
            self.assert_flags(
                CHECK_SH, lowered, f"threshold-loosened {CHECK}", config={key: value}
            )
            self.assert_flags(
                CHECK_SH,
                lowered,
                f"threshold-loosened {CHECK}",
                commit=True,
                config={key: value},
            )

        self.assert_flags(
            CHECK_SH,
            {".gitattributes": "scripts/*.sh -diff\n", **lowered},
            ["tool-config-added .gitattributes", f"threshold-loosened {CHECK}"],
        )
        self.assert_flags(
            CHECK_SH,
            {
                ".gitattributes": "* binary\n",
                **edit_file(CHECK_SH, CHECK, " -- -D warnings", ""),
            },
            [
                "tool-config-added .gitattributes",
                f"lint-weakened {CHECK}",
                f"gate-line-removed {CHECK}",
            ],
            commit=True,
        )
        self.assert_flags(
            CHECK_SH,
            {CHECK: None},
            f"gate-file-deleted {CHECK}",
            commit=True,
            config={"diff.mnemonicPrefix": "true"},
        )
        self.assert_flags(
            CHECK_SH,
            {".gitattributes": "scripts/*.sh diff=hide\n", **lowered},
            ["tool-config-added .gitattributes", f"threshold-loosened {CHECK}"],
            config={"diff.hide.textconv": "true"},
        )

    def test_floor_approved_and_reported(self) -> None:
        loosened = edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 ")
        line = approval("threshold-loosened", CHECK, "the floor the tree measures")
        for opts in (
            {"approved": line},
            {"commit": True, "message": f"test\n\n{line}\n"},
        ):
            res = run_guard(CHECK_SH, loosened, **opts)  # type: ignore[arg-type]
            self.assertEqual(res.status, 0, res.output)
            self.assertEqual(res.approved, [f"threshold-loosened {CHECK}"], res.output)
            self.assertIn(line, res.output)

        twice = edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 ")
        twice[CHECK] = (twice[CHECK] or "").replace("=45711520", "=55711520")
        res = run_guard(CHECK_SH, twice, approved=approval("threshold-loosened", CHECK))
        self.assertEqual(res.status, 0, res.output)
        self.assertEqual(res.approved, [f"threshold-loosened {CHECK}"] * 2, res.output)

        first = edit_file(CHECK_SH, CHECK, "COVERAGE_MIN=90 ", "COVERAGE_MIN=80 ")
        second: dict[str, str | None] = {
            CHECK: (first[CHECK] or "").replace("=45711520", "=55711520")
        }
        rng = run_guard(
            CHECK_SH,
            [first, second],
            commit=True,
            message=f"test\n\n{approval('threshold-loosened', CHECK)}",
        )
        self.assertEqual(rng.status, 0, rng.output)
        self.assertEqual(len(rng.approved), 2, rng.output)

        unused = run_guard(
            CHECK_SH,
            {"README.md": "more\n"},
            approved=approval("threshold-loosened", CHECK),
        )
        self.assertEqual(unused.status, 0, unused.output)
        self.assertRegex(unused.output, r"an approval that covers no finding")
        self.assertNotIn("FLOOR_APPROVED", SCRATCH_BASE_ENV)

        for other in (
            approval("threshold-removed", CHECK),
            approval("threshold-loosened", MESSAGES),
        ):
            self.assert_flags(
                CHECK_SH, loosened, f"threshold-loosened {CHECK}", approved=other
            )
        both = {
            **loosened,
            **edit_file(ROOT_TOML, ROOT, 'todo = "deny"', 'todo = "allow"'),
        }
        self.assert_flags(
            {**CHECK_SH, **ROOT_TOML},
            both,
            f"lint-weakened {ROOT}",
            approved=approval("threshold-loosened", CHECK),
        )

        old = f"test\n\n{approval('threshold-loosened', CHECK)}"
        self.assert_flags(
            CHECK_SH, loosened, f"threshold-loosened {CHECK}", base_message=old
        )
        self.assert_flags(
            CHECK_SH,
            loosened,
            f"threshold-loosened {CHECK}",
            base_message=old,
            commit=True,
        )

        for bad in (
            f"Floor-approved: threshold-loosened {CHECK}",
            f"Floor-approved: threshold-loosened {CHECK} — the reason",
            f"Floor-approved: threshold-loosened {CHECK} — the reason (an agent, 2026-11-24)",
            f"Floor-approved: threshold-loosened {CHECK} - the reason (the maintainer, 2026-11-24)",
            f"  {approval('threshold-loosened', CHECK)}",
        ):
            self.assert_flags(
                CHECK_SH,
                loosened,
                [f"threshold-loosened {CHECK}", "approval-malformed Floor-approved"],
                approved=bad,
            )
        self.assert_flags(
            CHECK_SH,
            edit_file(CHECK_SH, CHECK, '  step "floor guard"\n', ""),
            ["approval-malformed Floor-approved", f"gate-line-removed {CHECK}"],
            approved=approval("gate-line-removed", CHECK),
        )
        self.assert_flags(
            CHECK_SH,
            {"README.md": "more\n"},
            "approval-malformed Floor-approved",
            commit=True,
            message="test\n\nFloor-approved: anything",
        )

        rep = run_guard(
            CHECK_SH, edit_file(CHECK_SH, CHECK, '  step "floor guard"\n', "")
        )
        self.assertEqual(rep.status, 0, rep.output)
        self.assertRegex(rep.output, r"for the code reviewer to judge")
        self.assertIn(f'[gate-line-removed] {CHECK}: step "floor guard"', rep.output)


class RustAndConstraintsRulesTest(GuardTestCase):
    def test_rust_silenced_checkers_and_ignores(self) -> None:
        silenced = f"silenced-checker {LIB}"
        easier = f"test-made-easier {LIB}"

        for attr in (
            "#[cfg_attr(test, mutants::skip)]",
            "#[cfg_attr(coverage_nightly, coverage(off))]",
            "#[cfg_attr(\n    coverage_nightly,\n    coverage(off)\n)]",
            "#[cfg_attr(\n    test,\n    mutants::skip\n)]",
            '#[cfg_attr(\n    test, expect(dead_code, reason = "x")\n)]',
            "#[cfg_attr(all(test,\n    unix), allow(dead_code))]",
        ):
            self.assert_flags(
                LIB_RS, add_line(LIB_RS, LIB, "pub fn add", attr), silenced
            )

        self.assert_clean(
            LIB_RS,
            add_line(
                LIB_RS,
                LIB,
                "pub fn add",
                "#[cfg_attr(test, derive(Debug))]\n#[cfg_attr(coverage_nightly, inline)]",
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(LIB_RS, LIB, "    a + b\n", "    coverage(offset(a)) + b\n"),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    a + b\n",
                '    Some(a + b)\n        .filter(|n| *n > 0)\n        .expect("positive")\n',
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    a + b\n",
                '    let n = Some(a).expect("set"); n.max(b.min(a))\n',
            ),
        )

        for anchor, attr in [
            ("    #[test]", "    #[cfg(any())]"),
            ("#[cfg(test)]", "#![cfg(all(unix, any()))]"),
            ("    #[test]", "    #[cfg_attr(not(miri), cfg_attr(test, ignore))]"),
            ("    #[test]", '    #[cfg_attr(all(unix, test), ignore = "slow")]'),
            ("    #[test]", "    #[cfg_attr(unix, /* x */ ignore)]"),
            (
                "    #[test]",
                '    #[cfg_attr(\n        not(miri),\n        ignore = "a long reason"\n    )]',
            ),
            (
                "    #[test]",
                '    #[cfg_attr(\n        not(miri), ignore = "slow"\n    )]',
            ),
            (
                "    #[test]",
                "    #[cfg_attr(\n        not(miri),\n        ignore\n    )]",
            ),
            ("    #[test]", "    #[cfg(false)]"),
            ("    #[test]", "    #[cfg(all(unix, false))]"),
            ("    #[test]", "    #[cfg(not(all()))]"),
            ("    #[test]", "    #[cfg(not( all( ) ))]"),
        ]:
            self.assert_flags(LIB_RS, add_line(LIB_RS, LIB, anchor, attr), easier)

        self.assert_clean(
            LIB_RS,
            add_line(
                LIB_RS,
                LIB,
                "    #[test]",
                '    #[cfg_attr(test, doc = "flaky tests get ignored")]\n    #[cfg_attr(test, ignore_x)]',
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    a + b\n",
                "    let ignore = [a];\n    stop(ignore);\n    run(\n        ignore,\n        b,\n    )\n",
            ),
        )
        for attr in (
            "    #[cfg(any(unix, windows))]",
            "    #[cfg_attr(not(miri), cfg_attr(test, inline))]",
            "    #[cfg(not(any()))]",
            "    #[cfg(not( any( ) ))]",
            '    #[cfg(feature = "false")]',
        ):
            self.assert_clean(LIB_RS, add_line(LIB_RS, LIB, "    #[test]", attr))

    def test_assertions_and_deleted_or_removed_tests(self) -> None:
        for step in (
            "        .assert()\n",
            "        .success()\n",
            "        .code(0)\n",
            '        .stdout(predicates::str::contains("sb"))\n',
            '        .stderr("");\n',
        ):
            self.assert_reports(
                CLI_RS,
                edit_file(CLI_RS, CLI, step, ";\n" if step.endswith(";\n") else ""),
                f"assertion-removed {CLI}",
            )
        self.assert_reports(
            CLI_RS,
            edit_file(
                CLI_RS, CLI, "        .assert()\n        .failure();\n", "        ;\n"
            ),
            [f"assertion-removed {CLI}", f"assertion-removed {CLI}"],
        )
        self.assert_reports(
            CLI_RS,
            edit_file(
                CLI_RS, CLI, '.arg("--bad").assert().failure();', '.arg("--bad").ok();'
            ),
            f"assertion-removed {CLI}",
        )
        self.assert_clean(
            CLI_RS, edit_file(CLI_RS, CLI, '        .arg("version")\n', "")
        )
        self.assert_clean(
            RUN_RS,
            edit_file(
                RUN_RS,
                RUN,
                "        .stdout(Stdio::piped())\n        .stderr(std::process::Stdio::null())\n",
                "",
            ),
        )
        self.assert_clean(
            RUN_RS,
            edit_file(
                RUN_RS, RUN, '\n        .failure("Docker container start");', ";"
            ),
        )
        exit_code = {
            RUN: RUN_RS[RUN].replace(
                "    Ok(status.success())\n",
                "    Ok(status\n        .code()\n        .is_some())\n",
            )
        }
        self.assert_clean(
            exit_code,
            edit_file(
                exit_code,
                RUN,
                "        .code()\n        .is_some())\n",
                "        .success())\n",
            ),
        )

        split = {
            CLI: CLI_RS[CLI].replace(
                "        .code(0)\n",
                "        .code(\n            predicate::in_iter([0, 1]),\n        )\n",
            )
        }
        self.assert_reports(
            split,
            edit_file(
                split,
                CLI,
                "        .code(\n            predicate::in_iter([0, 1]),\n        )\n",
                "",
            ),
            f"assertion-removed {CLI}",
        )

        self.assert_reports(LIB_RS, {LIB: None}, f"test-deleted {LIB}")
        self.assert_reports(LIB_RS, {LIB: None}, f"test-deleted {LIB}", commit=True)
        tokio = {RUN: RUN_RS[RUN] + "\n#[tokio::test]\nasync fn runs() {}\n"}
        self.assert_reports(tokio, {RUN: None}, f"test-deleted {RUN}")
        self.assert_reports(CLI_RS, {CLI: None}, f"test-deleted {CLI}")
        self.assert_reports(
            {"crates/sb/tests/common/mod.rs": "pub fn sb() {}\n"},
            {"crates/sb/tests/common/mod.rs": None},
            "test-deleted crates/sb/tests/common/mod.rs",
        )
        self.assert_clean(
            {"docs/testing.md": "Unit tests carry #[test].\n"},
            {"docs/testing.md": None},
        )
        self.assert_clean(RUN_RS, {RUN: None})
        self.assert_reports(
            {**RUN_RS, **CLI_RS}, {RUN: None, CLI: None}, f"test-deleted {CLI}"
        )
        out_of_line = {RUN: RUN_RS[RUN] + "\n#[cfg(test)]\nmod tests;\n"}
        self.assert_clean(out_of_line, {RUN: None})

        self.assert_reports(
            LIB_RS, edit_file(LIB_RS, LIB, "    #[test]\n", ""), f"test-removed {LIB}"
        )
        self.assert_reports(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    #[test]\n    fn adds() {\n        assert_eq!(add(1, 2), 3);\n    }\n",
                "",
            ),
            [f"test-removed {LIB}", f"assertion-removed {LIB}"],
        )
        self.assert_reports(
            LIB_RS,
            edit_file(LIB_RS, LIB, "    #[test]", "    #[cfg_attr(any(), test)]"),
            f"test-removed {LIB}",
        )
        self.assert_reports(
            out_of_line,
            edit_file(out_of_line, RUN, "\n#[cfg(test)]\nmod tests;\n", ""),
            f"test-removed {RUN}",
        )
        self.assert_clean(
            LIB_RS, edit_file(LIB_RS, LIB, "    fn adds() {", "    fn adds_two() {")
        )
        self.assert_clean(
            LIB_RS, edit_file(LIB_RS, LIB, "    #[test]", "    #[tokio::test]")
        )
        doc = {"docs/testing.md": "Unit tests carry #[test].\nThey run in CI.\n"}
        self.assert_clean(
            doc, edit_file(doc, "docs/testing.md", "Unit tests carry #[test].\n", "")
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    #[test]\n    fn adds() {\n",
                "    #[test]\n    fn adds_more() {\n        let _ = add(0, 0);\n    }\n\n    #[test]\n    fn adds() {\n",
            ),
        )

        plain = {
            LIB: LIB_RS[LIB].replace(
                "        assert_eq!(add(1, 2), 3);\n", "        let _ = add(1, 2);\n"
            )
        }
        fn_block = "    #[test]\n    fn adds() {\n        let _ = add(1, 2);\n    }\n"
        commented_fn = "\n".join(
            "    // " + ln.strip() if ln else "" for ln in fn_block.split("\n")
        )
        self.assert_reports(
            plain, edit_file(plain, LIB, fn_block, commented_fn), f"test-removed {LIB}"
        )
        self.assert_clean(
            plain,
            edit_file(
                plain,
                LIB,
                "#[cfg(test)]\nmod tests {",
                "/// Each `#[test]` below runs in CI.\n#[cfg(test)]\nmod tests {",
            ),
        )

    def test_output_discarded(self) -> None:
        discarded = f"output-discarded {SPAWN}"
        for step in (
            "        .stdout(Stdio::null())",
            "        .stderr(std::process::Stdio::null())",
            "        .stderr( Stdio::null( ) )",
        ):
            self.assert_flags(
                SPAWN_RS,
                edit_file(SPAWN_RS, SPAWN, STDIN, STDIN + step + "\n"),
                discarded,
            )
            self.assert_clean(
                SPAWN_RS,
                edit_file(
                    SPAWN_RS,
                    SPAWN,
                    STDIN,
                    STDIN + step + " // a banner, nothing else\n",
                ),
            )
            self.assert_clean(
                SPAWN_RS,
                edit_file(
                    SPAWN_RS,
                    SPAWN,
                    STDIN,
                    "        // Its banner can't matter.\n" + step + "\n" + STDIN,
                ),
            )
        self.assert_clean(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                STDIN,
                "        // Its banner can't matter.\n"
                + STDIN
                + "        .stdout(Stdio::null())\n        .stderr(Stdio::piped())\n        .stderr(Stdio::null())\n",
            ),
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                STDIN,
                STDIN
                + "        .stdout(Stdio::null())\n        .stderr(Stdio::null())\n",
            ),
            [discarded, discarded],
        )
        self.assert_clean(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                STDIN,
                STDIN
                + "        .stdout(Stdio::piped())\n        .stderr(output.stderr())\n",
            ),
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                STDIN,
                "        //\n        .stdout(Stdio::null())\n" + STDIN,
            ),
            discarded,
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                '        .arg("x")\n',
                '        // Quiet.\n        .arg("x")\n        .stdout(Stdio::null())\n',
            ),
            discarded,
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                '        .arg("x")\n',
                '        .arg("x") // the argument\n        .stdout(Stdio::null())\n',
            ),
            discarded,
        )

        in_tests = edit_file(
            LIB_RS,
            LIB,
            "        assert_eq!(add(1, 2), 3);\n",
            '        let _ = std::process::Command::new("true").stdout(std::process::Stdio::null()).status();\n'
            "        assert_eq!(add(1, 2), 3);\n",
        )
        self.assert_flags(LIB_RS, in_tests, f"output-discarded {LIB}")
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    a + b\n",
                '    let _ = std::process::Command::new("true").stderr(std::process::Stdio::null()).status();\n    a + b\n',
            ),
        )
        self.assert_clean(
            RUN_RS,
            edit_file(
                RUN_RS,
                RUN,
                "        .stdout(Stdio::piped())\n",
                "        .stdout(Stdio::null())\n",
            ),
        )
        cfg_use = {RUN: "#[cfg(test)]\nuse std::fmt::Debug;\n\n" + RUN_RS[RUN]}
        self.assert_clean(
            cfg_use,
            edit_file(
                cfg_use,
                RUN,
                "        .stdout(Stdio::piped())\n",
                "        .stdout(Stdio::null())\n",
            ),
        )
        out_of_line = {RUN: "#[cfg(test)]\nmod testing;\n\n" + RUN_RS[RUN]}
        self.assert_clean(
            out_of_line,
            edit_file(
                out_of_line,
                RUN,
                "        .stdout(Stdio::piped())\n",
                "        .stdout(Stdio::null())\n",
            ),
        )
        before = {
            RUN: "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\n"
            + RUN_RS[RUN]
        }
        self.assert_clean(
            before,
            edit_file(
                before,
                RUN,
                "        .stdout(Stdio::piped())\n",
                "        .stdout(Stdio::null())\n",
            ),
        )
        self.assert_flags(
            before,
            edit_file(
                before,
                RUN,
                "    fn t() {}\n",
                '    fn t() {\n        let _ = Command::new("true").stdout(Stdio::null()).status();\n    }\n',
            ),
            f"output-discarded {RUN}",
        )
        tests_rs = "crates/tui/src/source/tests.rs"
        self.assert_flags(
            {tests_rs: SPAWN_RS[SPAWN]},
            edit_file(
                {tests_rs: SPAWN_RS[SPAWN]},
                tests_rs,
                STDIN,
                STDIN + "        .stderr(Stdio::null())\n",
            ),
            f"output-discarded {tests_rs}",
        )
        new_test = "crates/sb/tests/new.rs"
        self.assert_flags(
            {},
            {
                new_test: SPAWN_RS[SPAWN].replace(
                    STDIN, STDIN + "        .stdout(Stdio::null())\n"
                )
            },
            f"output-discarded {new_test}",
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS, SPAWN, STDIN, STDIN + "        .stdout(Stdio::null())\n"
            ),
            discarded,
            commit=True,
        )

    def test_host_reads_and_hand_skips(self) -> None:
        host_read = f"host-read {SPAWN}"
        fn_hdr = "#[test]\nfn runs() {\n"
        for line in (
            '    let _ = std::fs::read_to_string("/etc/os-release");',
            '    let _ = std::fs::read_to_string("/proc/self/status");',
            '    let _ = std::path::Path::new("/proc").exists();',
            '    let _ = std::fs::read_dir("/sys/class/net");',
            '    let _ = std::fs::read("/usr/share/misc/pci.ids");',
            '    let _ = std::path::Path::new("/var/log").exists();',
            '    let _ = std::path::Path::new("/run/systemd/system").exists();',
            '    let _ = std::env::var("SB_SOMETHING");',
            '    let _ = std::env::var_os("TERM");',
            "    let _ = env::vars().count();",
            "    let _ = dirs::home_dir();",
            '    let _ = std::env::var_os("HOME");',
        ):
            self.assert_flags(
                SPAWN_RS,
                edit_file(SPAWN_RS, SPAWN, fn_hdr, fn_hdr + line + "\n"),
                host_read,
            )
            self.assert_clean(
                SPAWN_RS,
                edit_file(
                    SPAWN_RS, SPAWN, fn_hdr, fn_hdr + line + " // its own process\n"
                ),
            )
            self.assert_clean(
                SPAWN_RS,
                edit_file(
                    SPAWN_RS,
                    SPAWN,
                    fn_hdr,
                    fn_hdr
                    + "    // The kernel's own file, on any host.\n"
                    + line
                    + "\n",
                ),
            )

        commented = {
            SPAWN: SPAWN_RS[SPAWN].replace(
                "    let mut child", "    // Its own status.\n    let mut child"
            )
        }
        self.assert_clean(
            commented,
            edit_file(
                commented,
                SPAWN,
                '        .arg("x")\n',
                '        .arg("/proc/self/status")\n',
            ),
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                fn_hdr,
                fn_hdr + '    //\n    let _ = std::env::var("X");\n',
            ),
            host_read,
        )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                fn_hdr,
                fn_hdr
                + '    // Why.\n    let a = 1;\n    let _ = std::env::var("X");\n',
            ),
            host_read,
        )
        for before in (
            "    // Why.\n\n",
            "    // Why.\n    let a = [\n        1,\n",
            "    // Why.\n    let a = 1; // one\n",
        ):
            self.assert_flags(
                SPAWN_RS,
                edit_file(
                    SPAWN_RS,
                    SPAWN,
                    fn_hdr,
                    fn_hdr + before + '    let _ = std::env::var("X");\n',
                ),
                host_read,
            )
        self.assert_flags(
            SPAWN_RS,
            edit_file(
                SPAWN_RS,
                SPAWN,
                '        .arg("x")\n',
                '        .arg("x")\n        .env("HOME", "/nowhere")\n',
            ),
            host_read,
        )
        for line in (
            '    let _ = std::fs::read("tests/fixtures/x");',
            '    let _ = std::fs::read("/tmp/x");',
            '    let _ = std::fs::File::create("/dev/full");',
            "    // Not /etc/os-release, an invented one.",
            '    let _ = env!("CARGO_MANIFEST_DIR");',
            '    let _ = "/etcetera";',
        ):
            self.assert_clean(
                SPAWN_RS, edit_file(SPAWN_RS, SPAWN, fn_hdr, fn_hdr + line + "\n")
            )

        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "    a + b\n",
                '    let _ = std::env::var("X");\n    a + b\n',
            ),
        )
        self.assert_flags(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                "        assert_eq!(add(1, 2), 3);\n",
                '        let _ = std::env::var("X");\n        assert_eq!(add(1, 2), 3);\n',
            ),
            f"host-read {LIB}",
        )
        new_read = "crates/sb/tests/new_read.rs"
        self.assert_flags(
            {},
            {
                new_read: '#[test]\nfn reads() {\n    let _ = std::fs::read("/etc/hostname");\n}\n'
            },
            f"host-read {new_read}",
        )

        # Rule 2e: hand skips
        adds = "        assert_eq!(add(1, 2), 3);\n"
        skipped = f"skip-added {LIB}"
        for cond in (
            "rustix::process::geteuid().as_raw() != 0",
            "!nix::unistd::Uid::effective().is_root()",
            "sb_cli_core::root::effective_uid() != 0",
        ):
            self.assert_reports(
                LIB_RS, edit_file(LIB_RS, LIB, adds, _hand_skip(cond) + adds), skipped
            )
        self.assert_flags(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                _hand_skip('std::env::var_os("SB_TEST_ROOT").is_none_or(|v| v != "1")')
                + adds,
            ),
            [skipped, f"host-read {LIB}"],
        )
        self.assert_reports(
            LIB_RS,
            edit_file(
                LIB_RS, LIB, adds, "        if geteuid() != 0 { return; }\n" + adds
            ),
            skipped,
        )
        self.assert_reports(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                '        // The root ask.\n        let Some(_) = std::env::var_os("SB_TEST_ROOT") else {\n            return;\n        };\n'
                + adds,
            ),
            skipped,
        )
        new_skip = "crates/sb/tests/new.rs"
        self.assert_reports(
            {},
            {new_skip: "#[test]\nfn t() {\n" + _hand_skip("geteuid() != 0") + "}\n"},
            f"skip-added {new_skip}",
        )
        self.assert_reports(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                "        match rustix::process::geteuid().as_raw() {\n            0 => {}\n            _ => return,\n        }\n"
                + adds,
            ),
            skipped,
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                _hand_skip("!sb_cli_core::testing::root_tests()") + adds,
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                "        let expected = if geteuid() == 0 { 3 } else { 3 };\n        assert_eq!(add(1, 2), expected);\n"
                + adds,
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                "        let uid = if geteuid() == 0 { 0 } else { 1 };\n        let Some(_) = Some(uid) else {\n            return;\n        };\n"
                + adds,
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                "        if geteuid() == 0 {\n            assert_eq!(add(0, 0), 0);\n        }\n        if add(1, 1) != 2 {\n            return;\n        }\n"
                + adds,
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS, LIB, adds, "        // if geteuid() != 0 { return; }\n" + adds
            ),
        )
        self.assert_clean(
            LIB_RS,
            edit_file(
                LIB_RS,
                LIB,
                adds,
                "        if !sb_cli_core::testing::root_tests() { // not geteuid\n            return;\n        }\n"
                + adds,
            ),
        )
        helper = "crates/cli-core/src/testing.rs"
        self.assert_clean(
            {helper: LIB_RS[LIB]},
            edit_file(
                {helper: LIB_RS[LIB]},
                helper,
                adds,
                _hand_skip('std::env::var_os("SB_TEST_ROOT").is_none()') + adds,
            ),
        )
        prod_skip = (
            "\n".join(
                line.removeprefix("    ")
                for line in _hand_skip("geteuid() != 0").splitlines()
            )
            + "\n"
        )
        self.assert_clean(
            LIB_RS, edit_file(LIB_RS, LIB, "    a + b\n", prod_skip + "    a + b\n")
        )
        self.assert_reports(
            LIB_RS,
            edit_file(LIB_RS, LIB, adds, _hand_skip("geteuid() != 0") + adds),
            skipped,
            commit=True,
        )

    def test_constraints_md_rules(self) -> None:
        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                CONTINUATION,
                "  removed from code that stays, unless it was slow.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                CONTINUATION,
                CONTINUATION + "\n  Tests of the prototypes are exempt.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                CONTINUATION,
                "  removed from code that stays, unless it was slow.",
            ),
            f"rule-changed {CONS}",
            commit=True,
        )
        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "warnings are errors.",
                "warnings are errors.\n  Prototypes are exempt.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "no deleted test, no assertion\n" + CONTINUATION,
                "no deleted test,\n  no assertion removed from code that stays, without a reason in the\n  commit message.",
            ),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                CONTINUATION + "\n",
                CONTINUATION + "\n- No secrets in source, tests\n  or logs.\n",
            ),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(CONSTRAINTS_MD, CONS, "  an interview.", "  a second interview."),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "- No test made easier:",
                "- No test made easier: no new skip.\n- No test made easier:",
            ),
        )

        res = run_guard(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD, CONS, "no deleted test,", "no deleted unit test,"
            ),
        )
        self.assertEqual(res.status, 1, res.output)
        self.assertIn(
            "[rule-changed] CONSTRAINTS.md: No test made easier: ...test, no assertion removed from  ->  ...unit test, no assertion removed\n",
            res.output,
        )

        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "≥ 90% covered",
                "≥ 90% covered, or ≥ 50% for tests",
            ),
            f"threshold-loosened {CONS}",
        )
        self.assert_flags(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD, CONS, "≤ 45 MB", "≤ 45 MB, or ≤ 60 MB with debug info"
            ),
            f"threshold-loosened {CONS}",
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "≥ 90% covered",
                "≥ 90% covered, and ≥ 95% for new crates",
            ),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(CONSTRAINTS_MD, CONS, "≤ 45 MB", "≤ 45 MB, or ≤ 40 MB stripped"),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "≥ 90% covered",
                "≥ 90% covered, in at most 5 minutes",
            ),
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD,
                CONS,
                "≥ 90% covered",
                "≥ 90% covered, or ≥ 90% for tests",
            ),
        )
        two = {
            CONS: CONSTRAINTS_MD[CONS].replace(
                "≥ 90% covered", "≥ 90% of lines and ≥ 80% of functions covered"
            )
        }
        self.assert_clean(
            two,
            edit_file(
                two,
                CONS,
                "80% of functions covered",
                "80% of functions covered, or ≥ 85% for tests",
            ),
        )
        self.assert_flags(
            two,
            edit_file(
                two,
                CONS,
                "80% of functions covered",
                "80% of functions covered, or ≥ 70% for tests",
            ),
            f"threshold-loosened {CONS}",
        )
        self.assert_clean(
            CONSTRAINTS_MD,
            edit_file(
                CONSTRAINTS_MD, CONS, "diff-cover 9 |", "diff-cover 9, since 2026 |"
            ),
        )

        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                "- Strict: tests always run.",
                "- Strict: tests usually run.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_clean(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                "- Strict: tests always run.",
                "- Strict:  tests always run.",
            ),
        )
        self.assert_flags(
            FLOOR_MD,
            edit_file(FLOOR_MD, CONS, "## Floor (always enforced)", "## The floor"),
            [f"rule-removed {CONS}"] * 3,
        )
        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                "- No test made easier",
                "## Guidance\n\n- No test made easier",
            ),
            f"rule-removed {CONS}",
        )
        self.assert_flags(
            FLOOR_MD,
            {
                CONS: FLOOR_MD[CONS]
                .replace("- Strict: tests always run.\n", "")
                .replace("| Tests |", "- Strict: tests always run.\n\n| Tests |")
            },
            f"rule-removed {CONS}",
        )
        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                "- Strict: tests always run.",
                "- Rigour: tests always run.",
            ),
            f"rule-removed {CONS}",
        )
        self.assert_clean(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                "## Enforced with numbers",
                "## Notes\n\nSee the ADRs.\n\n## Enforced with numbers",
            ),
        )

        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                CONTINUATION,
                CONTINUATION + "\nPrototype tests are exempt.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                CONTINUATION,
                CONTINUATION + "\n\n  Slow tests are exempt.",
            ),
            f"rule-changed {CONS}",
        )
        self.assert_flags(
            FLOOR_MD,
            edit_file(
                FLOOR_MD,
                CONS,
                CONTINUATION,
                CONTINUATION + "\n\nSlow tests are exempt.",
            ),
            f"rule-changed {CONS}",
        )
        tight = {
            CONS: FLOOR_MD[CONS].replace(
                CONTINUATION + "\n\n## Enforced", CONTINUATION + "\n## Enforced"
            )
        }
        self.assert_clean(
            tight,
            edit_file(
                tight, CONS, "## Enforced with numbers", "## Enforced, with numbers"
            ),
        )
        lead = {
            CONS: tight[CONS].replace(
                "## Enforced with numbers\n",
                "## Enforced with numbers\nThe numbers below gate a merge.\n",
            )
        }
        self.assert_clean(
            lead, edit_file(lead, CONS, "gate a merge.", "gate every merge.")
        )
        table = {
            CONS: FLOOR_MD[CONS].replace(
                CONTINUATION + "\n",
                CONTINUATION + "\n| Floor | Each bullet | review |\n",
            )
        }
        self.assert_clean(
            table,
            edit_file(
                table,
                CONS,
                "| Floor | Each bullet | review |",
                "| Floor | Each bullet | the review |",
            ),
        )
        after = {
            CONS: table[CONS].replace(
                "| review |\n", "| review |\nThe table above is read at review.\n"
            )
        }
        self.assert_clean(
            after, edit_file(after, CONS, "read at review.", "read at each review.")
        )


if __name__ == "__main__":
    unittest.main()
