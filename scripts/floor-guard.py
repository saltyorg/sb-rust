#!/usr/bin/env python3
"""floor-guard.py: diff-scoped enforcement of the CONSTRAINTS.md floor.

Ported from floor-guard.mjs (ADR-041), keeping the same contract, diff
plumbing, CONSTRAINTS.md checks, Rust patterns (rules 1 to 4), and gate-file
rules (rule 5) with Python 3 standard library only.

Usage: python3 scripts/floor-guard.py [--base <ref>]
  default base: HEAD (uncommitted and untracked work). Before handing back
  committed work, pass the commit the task started from.

Two kinds of finding (ADR-029):
- blocking: the gate's configuration, its thresholds and the suppressions,
  a test's child output discarded and a test's read of the host, each
  without its reason (every rule but those reported, rule 6). One passes
  only with the maintainer's approval, a `Floor-approved:` line (rule 7).
- reported: a removed assertion, a removed or deleted test, a removed
  or changed line of a gate script, and a hand-rolled root or euid skip
  in test code. They are printed for the code reviewer, who judges each
  against the commit message, and never fail.

Exit: 0 no blocking finding without an approval (the reported ones and
the approved ones are printed), 1 a blocking finding, 2 the guard could
not run.
"""

from __future__ import annotations

import os
import re
import subprocess  # nosec B404 # invokes git with list argv (shell=False)
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import NoReturn


@dataclass(frozen=True)
class AddedLine:
    file: str
    text: str
    line: int


@dataclass(frozen=True)
class RemovedLine:
    file: str
    text: str


@dataclass(frozen=True)
class Finding:
    rule: str
    file: str
    text: str


@dataclass(frozen=True)
class ApprovedFinding:
    rule: str
    file: str
    text: str
    line: str


@dataclass(frozen=True)
class Threshold:
    value: float
    direction: str | None


@dataclass(frozen=True)
class LimitDef:
    name: str
    direction: str
    value: str
    rest: bool
    text: str


@dataclass(frozen=True)
class TomlItem:
    table: str
    key: str
    value: str
    line: str


def bail(msg: str) -> NoReturn:
    print(f"floor-guard: {msg}", file=sys.stderr)
    sys.exit(2)


def git(args: list[str], *, diff_exit: bool = False) -> str | None:
    """Run git with list argv; return stdout or None on failure.

    `git diff --no-index` exits 1 whenever the two sides differ, which is the
    normal case for a new file, so that output is kept when `diff_exit=True`.
    """
    try:
        # core.quotePath off: git would otherwise write a path with a byte
        # above 0x7f C-quoted (`"caf\303\251.rs"`), which then reads as no
        # Rust file (https://git-scm.com/docs/git-config#Documentation/git-config.txt-corequotePath).
        proc = subprocess.run(  # nosec B603 B607 # fixed git executable, list argv
            ["git", "-c", "core.quotePath=false", *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
    except OSError:
        return None
    if proc.returncode == 0:
        return proc.stdout
    if diff_exit and proc.returncode == 1:
        return proc.stdout
    return None


def parse_base(argv: list[str]) -> str:
    if "--base" in argv:
        idx = argv.index("--base")
        if idx + 1 >= len(argv):
            bail("--base requires a ref")
        return argv[idx + 1]
    return "HEAD"


def is_rust(path: str) -> bool:
    return path.endswith(".rs")


def is_test(path: str) -> bool:
    return is_rust(path) and (
        bool(re.search(r"(^|/)tests/", path)) or path.endswith("_test.rs")
    )


def is_test_file(path: str) -> bool:
    return is_test(path) or bool(re.search(r"(^|/)tests\.rs$", path))


def is_constraints(path: str) -> bool:
    return bool(re.search(r"(^|/)CONSTRAINTS\.md$", path))


# 1. Silenced checker.
SUPPRESSIONS = re.compile(
    r"#!?\[\s*(allow|expect)\s*\(|[(,]\s*(allow|expect)\s*\(|^\s*(allow|expect)\s*\("
    r"|\bcoverage\s*\(\s*off\b|\bmutants::skip|gitleaks:allow"
)

# 4. Unfinished work.
STUBS = re.compile(r"\btodo!\s*\(|\bunimplemented!\s*\(|\bTODO\b|\bFIXME\b|\bXXX\b")

# 2. A test made easier.
IGNORE_SKIP = re.compile(
    r'#\[\s*ignore\b|#\[\s*cfg_attr\s*\(.*\bignore\b|^\s*ignore\s*(=\s*"|\)|$)'
    r'|[(,]\s*ignore\s*=\s*"'
)
CFG_ATTR_START = re.compile(r"#!?\[\s*cfg\s*(?=\()")
CFG_IMPOSSIBLE_SIMPLE = re.compile(
    r"[(,]\s*false\s*[,)]|\bnot\s*\(\s*all\s*\(\s*\)\s*\)"
)
ANY_EMPTY = re.compile(r"\bany\s*\(\s*\)")
NOT_OPEN_SUFFIX = re.compile(r"\bnot\s*\(\s*$")


def is_test_made_easier(text: str) -> bool:
    if IGNORE_SKIP.search(text):
        return True
    m_cfg = CFG_ATTR_START.search(text)
    if not m_cfg:
        return False
    rest = text[m_cfg.end() :]
    if CFG_IMPOSSIBLE_SIMPLE.search(rest):
        return True
    for m_any in ANY_EMPTY.finditer(rest):
        if not NOT_OPEN_SUFFIX.search(rest[: m_any.start()]):
            return True
    return False


# Assertions in Rust code (macros and assert_cmd chain steps).
ASSERTS = re.compile(
    r"\b(assert|assert_eq|assert_ne|debug_assert|prop_assert|insta::assert_\w+)!"
    r"|\.assert\s*\(\s*\)"
    r"|^\s*\.(success|failure)\s*\(\s*\)"
    r"|^\s*\.code\s*\(\s*([^\s)]|$)"
    r"|^\s*\.(stdout|stderr)\s*\((?!\s*(?:\w+::)*Stdio::)"
)

TEST_ATTR = re.compile(r"#\[\s*(?:\w+::)*test\b")
TEST_LINE = re.compile(r"#\[\s*(?:\w+::)*test\b|#\[\s*cfg\s*\(\s*test\s*\)\s*\]")

# 1b/2c. CONSTRAINTS.md rules and thresholds.
MIN_BEFORE = re.compile(
    r"(>=|>|≥|at least|minimum|\bmin\b|no less than|not fall|not drop)\s*$"
)
MAX_BEFORE = re.compile(
    r"(<=|<|≤|at most|maximum|\bmax\b|no more than|under|below|not grow|not exceed)\s*$"
)
MIN_AFTER = re.compile(r"^\s*\S*\s*(or more|or higher|must not fall|must not drop)")
MAX_AFTER = re.compile(r"^\s*\S*\s*(or less|or lower|must not grow|must not exceed)")
NUMBER_RE = re.compile(r"\d+(?:\.\d+)?")
EXCEPTION_ROW = re.compile(r"^\| *(W|E)\d+ *\|")


def rule_key(text: str) -> str | None:
    s = text.strip()
    if s.startswith("|"):
        cells = [c.strip() for c in s.split("|") if c.strip()]
        return cells[0] if cells else ""
    if s.startswith(("- ", "* ")):
        return s[2:].split(":")[0].strip()
    return None


def is_exception(text: str) -> bool:
    return bool(EXCEPTION_ROW.search(text.strip()))


def thresholds(text: str) -> list[Threshold]:
    out: list[Threshold] = []
    for m in NUMBER_RE.finditer(text):
        before = text[max(0, m.start() - 24) : m.start()].lower()
        after = text[m.end() : m.end() + 40].lower()
        if MIN_BEFORE.search(before) or MIN_AFTER.search(after):
            direction: str | None = "min"
        elif MAX_BEFORE.search(before) or MAX_AFTER.search(after):
            direction = "max"
        else:
            direction = None
        out.append(Threshold(value=float(m.group(0)), direction=direction))
    return out


# 2d/2e/2f. Test code heuristics.
DISCARDS = re.compile(r"\.(stdout|stderr)\s*\(\s*(?:\w+::)*Stdio::null\s*\(\s*\)\s*\)")
STDIO_STEP = re.compile(
    r"^\s*\.(stdin|stdout|stderr)\s*\(\s*(?:\w+::)*Stdio::\w+\s*\(\s*\)\s*\)\s*;?\s*$"
)
REASON_LINE = re.compile(r"^\s*//+\s*\S")
REASON_AFTER = re.compile(r"\)\s*;?\s*//+\s*\S")
TEST_MODULE = re.compile(r"^\s*#\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*$")
INLINE_MODULE = re.compile(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{\s*$")

SKIP_CONDITION = re.compile(
    r"^(?=.*\b(if|else|match)\b)(?=.*\b(SB_TEST_ROOT|effective_uid|geteuid|is_root)\b)"
)
SKIP_HELPER = "crates/cli-core/src/testing.rs"

HOST_READ = re.compile(
    r'"/(?:usr/share|etc|proc|sys|var|run)(?:/[^"]*)?"'
    r'|"HOME"|\bhome_dir\s*\(|\benv::vars?(?:_os)?\s*\('
)
TRAILING_REASON = re.compile(r'//+\s*\S[^"]*$')
STATEMENT_END = re.compile(r"[;,{}]\s*$")


def uncommented(line: str) -> str:
    return re.sub(r"//.*$", "", line)


# 5. Gate files and tool configs.
GATE_SCRIPTS = (
    "scripts/check.sh",
    "scripts/floor-guard.py",
    "scripts/check-commit-messages.sh",
)
TOOL_CONFIGS = (
    ".cargo/mutants.toml",
    ".cargo/config.toml",
    ".cargo/config",
    "clippy.toml",
    ".clippy.toml",
    ".gitleaksignore",
    ".gitleaks.toml",
    "rust-toolchain",
    ".gitattributes",
    ".config/nextest.toml",
)
LINTER_CONFIGS = (
    ".github/zizmor.yml",
    ".github/zizmor.yaml",
    "zizmor.yml",
    "zizmor.yaml",
)


def is_gate_script(path: str) -> bool:
    return path in GATE_SCRIPTS


def is_test_script(path: str) -> bool:
    return bool(re.fullmatch(r"crates/[^/]+/tests/[^/]+\.sh", path))


def is_manifest(path: str) -> bool:
    return path == "Cargo.toml" or bool(re.fullmatch(r"crates/[^/]+/Cargo\.toml", path))


def is_tool_config(path: str) -> bool:
    return any(
        path == name or (path.startswith("crates/") and path.endswith("/" + name))
        for name in TOOL_CONFIGS
    )


def is_code(_path: str, text: str) -> bool:
    stripped = text.strip()
    return bool(stripped) and not stripped.startswith("#")


# 1c. CONSTRAINTS.md Floor bullets.
def floor_bullets(text: str | None) -> list[tuple[str | None, list[str]]]:
    out: list[tuple[str | None, list[str]]] = []
    in_floor = False
    bullet: tuple[str | None, list[str]] | None = None
    for line in (text or "").split("\n"):
        if not line.strip():
            continue
        if re.match(r"^#{1,6}(\s|$)", line):
            if line.startswith("## "):
                in_floor = bool(re.match(r"^## Floor\b", line))
            bullet = None
        elif in_floor and line.startswith(("- ", "* ")):
            bullet = (rule_key(line), [line])
            out.append(bullet)
        elif bullet is not None and not line.lstrip().startswith("|"):
            bullet[1].append(line)
        else:
            bullet = None
    return out


# TOML reader for deny.toml, Cargo.toml, and rust-toolchain.toml.
QUOTED = re.compile(r'"[^"]*"|\'[^\']*\'')
TOML_KEY = re.compile(
    r'^((?:[\w-]+|"[^"]*"|\'[^\']*\')(?:\s*\.\s*(?:[\w-]+|"[^"]*"|\'[^\']*\'))*)\s*=\s*(.*)$'
)


def toml_strings(text: str) -> list[str]:
    return [q[1:-1] for q in QUOTED.findall(text)]


def toml_code(raw: str) -> str:
    quote: str | None = None
    for i, ch in enumerate(raw):
        if quote is not None:
            if ch == quote:
                quote = None
        elif ch in ('"', "'"):
            quote = ch
        elif ch == "#":
            return raw[:i].strip()
    return raw.strip()


def toml_items(text: str | None) -> list[TomlItem]:
    out: list[TomlItem] = []
    table = ""
    array: str | None = None
    depth = 0
    for raw in (text or "").split("\n"):
        line = toml_code(raw)
        if not line:
            continue
        header = re.fullmatch(r"\[\[?([^[\]]+)\]\]?", line) if depth == 0 else None
        if header:
            table = re.sub(r"[\"' \t]", "", header.group(1))
            continue
        pair = TOML_KEY.match(line) if depth == 0 else None
        if pair:
            key = re.sub(r"[\"' \t]", "", pair.group(1))
            value = pair.group(2)
        else:
            key = array or ""
            value = line
        out.append(TomlItem(table=table, key=key, value=value, line=line))
        bare = QUOTED.sub("", value)
        opens = sum(1 for c in bare if c in "[{")
        closes = sum(1 for c in bare if c in "]}")
        depth = max(0, depth + opens - closes)
        array = key if depth > 0 else None
    return out


# 5b. Shell thresholds.
DECLARED = r"^\s*(?:(?:readonly|export|local|declare(?:\s+-\w+)*)\s+)?"
LIMIT_RE = re.compile(DECLARED + r"([A-Z0-9_]+)=(\S*)(.*)$")
LIMIT_DIR_RE = re.compile(r"(?:^|_)(MIN|MAX)(?:_|$)")


def parse_limit(text: str) -> LimitDef | None:
    m = LIMIT_RE.match(text)
    if not m:
        return None
    m_dir = LIMIT_DIR_RE.search(m.group(1))
    if not m_dir:
        return None
    rest = not re.fullmatch(r"\s*(#.*)?", m.group(3))
    return LimitDef(
        name=m.group(1),
        direction=m_dir.group(1),
        value=m.group(2),
        rest=rest,
        text=text,
    )


# 5d. Disablers and expected_failure.
EXPECTED_FAILURE = re.compile(
    r"\bexpected_failure\b|^\s*(?:function\s+)?expected_failure\w*\s*\(\)|"
    + DECLARED
    + r"expected_failure\w*\+?=",
    re.IGNORECASE,
)
DISABLERS = (
    re.compile(r"(^|[\s;{&|(])exit\s+0\b"),
    re.compile(r"\bif\s*\(?\s*false\b", re.IGNORECASE),
    re.compile(r"\bset\s+\+\w*e"),
    re.compile(r"(^|[\s;]):\s*<<"),
    re.compile(r"(?:sys\.|os\._)?exit\(\s*0?\s*\)"),
    re.compile(r"\braise\s+SystemExit\(\s*0?\s*\)"),
    re.compile(r"--cap-lints"),
)
SHELL_GATE_DISABLERS = (
    re.compile(r"(^|[\s;{&|])return(\s+0)?\s*(;|\}|#|$)"),
    re.compile(r"(^|[\s;{&|(])exit\s*(;|\}|#|$)"),
    re.compile(r"\|\|\s*(true\b|:(\s|;|$))"),
)
PYTHON_GATE_DISABLERS = (re.compile(r"(^|[\s;])return\s+0\s*(;|#|$)"),)

# 5j. Lint flags on gate scripts.
LINT_FLAG = re.compile(
    r'(?:^|[\s"\'=])(?:-([DAW])\s*|--(deny|allow|warn|force-warn)(?:\s+|=))([a-z][\w:-]*)'
)
LONG_LINT = {"deny": "D", "allow": "A", "warn": "W", "force-warn": "W"}

ZIZMOR_IGNORE = re.compile(r"\bzizmor\s*:\s*ignore\b")
REPORTED_RULES = frozenset(
    {
        "assertion-removed",
        "test-removed",
        "test-deleted",
        "gate-line-removed",
        "skip-added",
    }
)
APPROVAL_RE = re.compile(
    r"^Floor-approved: ([^ ]+) ([^ ]+) — ([^ ].*) \(the maintainer, \d{4}-\d{2}-\d{2}\)$"
)


def parse_mutation_testers(text: str | None) -> dict[str, list[str]]:
    code = "\n".join(
        line for line in (text or "").split("\n") if is_code("scripts/check.sh", line)
    )
    mapping: dict[str, list[str]] = {}

    def add_entries(segment: str) -> None:
        for m in re.finditer(r"\[([^\]]+)\]\+?=\s*[\"']?([^\"'\n)]*)", segment):
            crate = m.group(1)
            entries = [w for w in m.group(2).split() if w]
            mapping.setdefault(crate, []).extend(entries)

    for m in re.finditer(r"MUTATION_TESTERS\+?=\(([^)]*)\)", code):
        add_entries(m.group(1))
    for m in re.finditer(r"MUTATION_TESTERS(\[[^\]]+\]\+?=.*)", code):
        add_entries(m.group(1))
    return mapping


def count_lint_flags(text: str | None, path: str) -> dict[str, int]:
    counts: dict[str, int] = {}
    joined = (text or "").replace("\\\n", " ")
    for raw in joined.split("\n"):
        line = re.sub(r"(^|\s)#.*$", "", raw)
        if not is_code(path, raw) or not re.search(
            r"\b(cargo|clippy|rustc|RUSTFLAGS)\b", line
        ):
            continue
        for m in LINT_FLAG.finditer(line):
            short, long_name, lint = m.group(1), m.group(2), m.group(3)
            flag_key = f"-{short or LONG_LINT[long_name]} {lint}"
            counts[flag_key] = counts.get(flag_key, 0) + 1
    return counts


LINT_LEVELS = ("allow", "warn", "deny", "forbid")


def same_toml_item(a: TomlItem, b: TomlItem) -> bool:
    return a.table == b.table and a.key == b.key and a.value == b.value


def has_word(item: TomlItem) -> bool:
    return bool(re.search(r"\w", item.value))


def deny_list_rule(item: TomlItem) -> str | None:
    if item.table == "advisories" and item.key == "ignore":
        return "advisory-ignored"
    if item.table == "licenses" and item.key in ("allow", "exceptions"):
        return "licence-added"
    if item.table == "licenses.exceptions":
        return "licence-added" if item.key == "allow" else "none"
    if item.table == "licenses.private" and item.key == "ignore":
        return "licence-ignored"
    if item.table == "bans" and item.key in ("skip", "skip-tree"):
        return "ban-skipped"
    return None


def parse_deny_wrappers(items: list[TomlItem]) -> dict[str, list[str]]:
    w_map: dict[str, list[str]] = {}
    bans = " ".join(i.line for i in items if i.table == "bans")
    for m in re.finditer(
        r'crate\s*=\s*("[^"]*"|\'[^\']*\')[^{}]*?wrappers\s*=\s*\[([^\]]*)\]',
        bans,
    ):
        crate = m.group(1)[1:-1]
        w_map.setdefault(crate, []).extend(toml_strings(m.group(2)))
    return w_map


def manifest_lints(text: str | None) -> dict[str, str]:
    out_lints: dict[str, str] = {}
    for it in toml_items(text):
        full = ".".join(part for part in (it.table, it.key) if part)
        if re.match(r"^(workspace\.)?lints(\.|$)", full):
            out_lints[full] = it.line
    return out_lints


def lint_level(line: str) -> int:
    m_lvl = re.search(r'["\'](allow|warn|deny|forbid)["\']', line)
    return LINT_LEVELS.index(m_lvl.group(1)) if m_lvl else -1


def toolchain_vals(text: str | None, key: str) -> list[str]:
    vals: list[str] = []
    for it in toml_items(text):
        if it.table == "toolchain" and it.key == key:
            vals.extend(toml_strings(it.line))
    return vals


def main(argv: list[str]) -> int:
    base = parse_base(argv)

    top_raw = git(["rev-parse", "--show-toplevel"])
    if not top_raw or not top_raw.strip():
        bail("not inside a git work tree")
    os.chdir(top_raw.strip())

    merge_base_raw = git(["merge-base", base, "HEAD"])
    if not merge_base_raw or not merge_base_raw.strip():
        bail(f"no merge base against {base}")
    merge_base = merge_base_raw.strip()

    diff_cmd = [
        "diff",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--text",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]
    tracked = git([*diff_cmd, "--unified=0", merge_base, "--"])
    if tracked is None:
        bail(f"could not diff against {merge_base}")

    # The file lists NUL-separated (-z): a name holding a quote, a backslash
    # or a control character is quoted even with core.quotePath off.
    untracked_raw = git(["ls-files", "-z", "--others", "--exclude-standard"])
    if untracked_raw is None:
        bail("could not list untracked files")
    untracked_files = [f for f in untracked_raw.split("\0") if f]
    untracked_parts: list[str] = []
    # `--` before the paths: an untracked file named `-v` is a path, not an
    # option.
    for uf in untracked_files:
        d = git(
            [*diff_cmd, "--no-index", "--unified=0", "--", "/dev/null", uf],
            diff_exit=True,
        )
        if d is None:
            bail(f"could not diff untracked file {uf}")
        untracked_parts.append(d)
    diff = tracked + "\n" + "\n".join(untracked_parts)

    added: list[AddedLine] = []
    removed: list[RemovedLine] = []
    deleted: list[str] = []

    # git ends a `---` or `+++` line's path with a tab when the path holds a
    # space (git 2.34 and 2.43 alike).
    def path_of(raw_path: str) -> str:
        return re.sub(r"^[ab]/", "", raw_path.removesuffix("\t"))

    cur_file = ""
    old_file = ""
    in_header = False
    new_line = 0
    for line in diff.split("\n"):
        if line.startswith("diff "):
            in_header = True
        elif line.startswith("@@"):
            in_header = False
            m_hunk = re.match(r"^@@ -\d+(?:,\d+)? \+(\d+)", line)
            new_line = int(m_hunk.group(1)) if m_hunk else 0
        elif in_header:
            if line.startswith("--- "):
                old_file = path_of(line[4:])
            elif line.startswith("+++ "):
                new_file = path_of(line[4:])
                cur_file = old_file if new_file == "/dev/null" else new_file
                if new_file == "/dev/null":
                    deleted.append(cur_file)
        elif line.startswith("+"):
            added.append(AddedLine(file=cur_file, text=line[1:], line=new_line))
            new_line += 1
        elif line.startswith("-"):
            removed.append(RemovedLine(file=cur_file, text=line[1:]))

    deleted_set = set(deleted)
    findings: list[Finding] = []

    def flag(rule: str, path: str, text: str) -> None:
        findings.append(Finding(rule=rule, file=path, text=text.strip()[:120]))

    # Rules 1, 2, 4, and new CONSTRAINTS.md exception rows.
    for item in added:
        if is_rust(item.file) and SUPPRESSIONS.search(item.text):
            flag("silenced-checker", item.file, item.text)
        if is_rust(item.file) and STUBS.search(item.text):
            flag("unfinished-work", item.file, item.text)
        if is_rust(item.file) and is_test_made_easier(item.text):
            flag("test-made-easier", item.file, item.text)
        if is_constraints(item.file) and EXCEPTION_ROW.search(item.text):
            flag("new-exception", item.file, item.text)

    # 2b. Deleted test files, removed test attributes, removed assertions.
    def held_tests(path: str) -> bool:
        return any(r.file == path and TEST_ATTR.search(r.text) for r in removed)

    for path in deleted:
        if is_test(path) or (is_rust(path) and held_tests(path)):
            flag("test-deleted", path, "file deleted")

    def count_test_lines(
        entries: list[AddedLine] | list[RemovedLine],
        path: str,
        *,
        skip_comments: bool,
    ) -> int:
        total = 0
        for entry in entries:
            if entry.file != path:
                continue
            if skip_comments and entry.text.lstrip().startswith("//"):
                continue
            if TEST_LINE.search(entry.text):
                total += 1
        return total

    removed_files = list(dict.fromkeys(r.file for r in removed))
    for path in removed_files:
        if not is_rust(path) or path in deleted_set:
            continue
        gone = count_test_lines(removed, path, skip_comments=False)
        come = count_test_lines(added, path, skip_comments=True)
        if gone > come:
            flag(
                "test-removed",
                path,
                f"{gone} test attribute line(s) removed, {come} added",
            )

    for r_item in removed:
        if (
            is_rust(r_item.file)
            and r_item.file not in deleted_set
            and ASSERTS.search(r_item.text)
        ):
            flag("assertion-removed", r_item.file, r_item.text)

    # 1b/2c. CONSTRAINTS.md rules and thresholds.
    removed_rules = [
        r for r in removed if is_constraints(r.file) and rule_key(r.text) is not None
    ]
    added_rules = [
        a for a in added if is_constraints(a.file) and rule_key(a.text) is not None
    ]
    for r_rule in removed_rules:
        r_key = rule_key(r_rule.text)
        matched = next((a for a in added_rules if rule_key(a.text) == r_key), None)
        if matched is None:
            if not is_exception(r_rule.text):
                flag("rule-removed", r_rule.file, r_rule.text)
            continue
        before_th = thresholds(r_rule.text)
        after_th = thresholds(matched.text)
        verdict: str | None = None
        for direction in ("min", "max", None):
            was = [x for x in before_th if x.direction == direction]
            now = [x for x in after_th if x.direction == direction]
            for i, b_val in enumerate(was):
                if verdict is not None:
                    break
                if i >= len(now):
                    verdict = "threshold-removed"
                elif now[i].value == b_val.value:
                    continue
                elif (
                    (direction == "min" and now[i].value < b_val.value)
                    or (direction == "max" and now[i].value > b_val.value)
                    or direction is None
                ):
                    verdict = (
                        "threshold-loosened"
                        if direction is not None
                        else "threshold-changed"
                    )
            if verdict is None and direction is not None and was:
                loosest = (
                    min(x.value for x in was)
                    if direction == "min"
                    else max(x.value for x in was)
                )
                extra = now[len(was) :]
                if any(
                    (n.value < loosest if direction == "min" else n.value > loosest)
                    for n in extra
                ):
                    verdict = "threshold-loosened"
        if verdict is not None:
            flag(verdict, r_rule.file, f"{r_rule.text}  ->  {matched.text}")

    # Cached work-tree line reader and inline #[cfg(test)] range finder.
    work_lines_cache: dict[str, list[str]] = {}
    test_modules_cache: dict[str, list[tuple[int, int]]] = {}

    def work_text(path: str) -> list[str]:
        if path not in work_lines_cache:
            try:
                content = Path(path).read_text(encoding="utf-8", errors="replace")
            except FileNotFoundError:
                work_lines_cache[path] = []
            except OSError:
                bail(f"could not read {path}")
            else:
                work_lines_cache[path] = content.split("\n")
        return work_lines_cache[path]

    def in_test_module(path: str, lines: list[str], line_no: int) -> bool:
        if path not in test_modules_cache:
            ranges: list[tuple[int, int]] = []
            for i, raw in enumerate(lines):
                if not TEST_MODULE.match(raw):
                    continue
                j = i + 1
                while j < len(lines) and (
                    not lines[j].strip() or lines[j].lstrip().startswith("#[")
                ):
                    j += 1
                m_mod = INLINE_MODULE.match(lines[j]) if j < len(lines) else None
                if not m_mod:
                    continue
                k = j + 1
                closing = m_mod.group(1) + "}"
                while k < len(lines) and lines[k].rstrip() != closing:
                    k += 1
                ranges.append((j + 1, k + 1))
            test_modules_cache[path] = ranges
        return any(start < line_no < end for start, end in test_modules_cache[path])

    # 2d. Discarded child stdout/stderr in test code.
    for item in added:
        if (
            not is_rust(item.file)
            or not DISCARDS.search(item.text)
            or REASON_AFTER.search(item.text)
        ):
            continue
        lines = work_text(item.file)
        if not is_test_file(item.file) and not in_test_module(
            item.file, lines, item.line
        ):
            continue
        above = item.line - 2
        while above >= 0 and STDIO_STEP.match(lines[above]):
            above -= 1
        if above >= 0 and REASON_LINE.match(lines[above]):
            continue
        flag("output-discarded", item.file, item.text)

    # 2e. Hand-rolled root or euid skip in test code.
    for item in added:
        code = uncommented(item.text)
        if (
            not is_rust(item.file)
            or item.file == SKIP_HELPER
            or not SKIP_CONDITION.search(code)
        ):
            continue
        lines = work_text(item.file)
        if not is_test_file(item.file) and not in_test_module(
            item.file, lines, item.line
        ):
            continue
        block = [code]
        opens = code.count("{")
        if opens == 0 or opens != code.count("}"):
            for idx in range(item.line, min(len(lines), item.line + 5)):
                block.append(uncommented(lines[idx]))
                if re.match(r"^\s*\}", lines[idx]):
                    break
        if any(re.search(r"\breturn\b", b_line) for b_line in block):
            flag("skip-added", item.file, item.text)

    # 2f. Host path or environment read in test code without reason comment.
    for item in added:
        if (
            not is_rust(item.file)
            or item.file == SKIP_HELPER
            or not HOST_READ.search(uncommented(item.text))
            or TRAILING_REASON.search(item.text)
        ):
            continue
        lines = work_text(item.file)
        if not is_test_file(item.file) and not in_test_module(
            item.file, lines, item.line
        ):
            continue
        above = item.line - 2
        while (
            above >= 0
            and not REASON_LINE.match(lines[above])
            and lines[above].strip() != ""
            and not STATEMENT_END.search(uncommented(lines[above]))
        ):
            above -= 1
        if above >= 0 and REASON_LINE.match(lines[above]):
            continue
        flag("host-read", item.file, item.text)

    # Changed file list and cached old/new readers.
    changed_raw = git([*diff_cmd, "--name-only", "-z", merge_base, "--"])
    if changed_raw is None:
        bail("could not list the changed files")
    changed = [f for f in (changed_raw.split("\0") + untracked_files) if f]

    at_base_cache: dict[str, str | None] = {}

    def old_text(path: str) -> str | None:
        if path in at_base_cache:
            return at_base_cache[path]
        listed = git(["ls-tree", "--name-only", merge_base, "--", path])
        if listed is None:
            bail(f"could not look for {path} at {merge_base}")
        if not listed.strip():
            at_base_cache[path] = None
            return None
        content = git(["show", f"{merge_base}:{path}"])
        if content is None:
            bail(f"could not read {path} at {merge_base}")
        at_base_cache[path] = content
        return content

    def new_text(path: str) -> str | None:
        try:
            return Path(path).read_text(encoding="utf-8", errors="replace")
        except FileNotFoundError:
            return None
        except OSError:
            bail(f"could not read {path}")

    # 1c. CONSTRAINTS.md Floor bullets.
    for path in (f for f in changed if is_constraints(f)):
        now_bullets = floor_bullets(new_text(path))
        for was_key, was_lines in floor_bullets(old_text(path)):
            w_words = " ".join(was_lines).strip().split()
            same = [b for b in now_bullets if b[0] == was_key]
            matched_bullet = next(
                (b for b in same if " ".join(b[1]).strip().split() == w_words),
                same[0] if same else None,
            )
            if matched_bullet is None:
                first = was_lines[0].strip()[:120]
                if not any(
                    x.rule == "rule-removed" and x.file == path and x.text == first
                    for x in findings
                ):
                    flag("rule-removed", path, first)
                continue
            n_words = " ".join(matched_bullet[1]).strip().split()
            if w_words == n_words:
                continue
            at = 0
            while (
                at < len(w_words) and at < len(n_words) and w_words[at] == n_words[at]
            ):
                at += 1
            was_snip = " ".join(w_words[at : at + 5])
            now_snip = " ".join(n_words[at : at + 5])
            flag("rule-changed", path, f"{was_key}: ...{was_snip}  ->  ...{now_snip}")

    # 5a. Deleted gate files.
    for path in deleted:
        if (
            is_gate_script(path)
            or is_test_script(path)
            or path in ("deny.toml", "rust-toolchain.toml", "clippy.toml")
        ):
            flag("gate-file-deleted", path, "file deleted")

    # 5b. Shell thresholds.
    def is_shell_gate(path: str) -> bool:
        return path.endswith(".sh") and (is_gate_script(path) or is_test_script(path))

    for path in (f for f in changed if is_shell_gate(f)):
        if new_text(path) is None:
            continue
        now_limits: list[LimitDef] = []
        for a_item in added:
            if a_item.file == path:
                parsed = parse_limit(a_item.text)
                if parsed is not None:
                    now_limits.append(parsed)
        was_limits: list[LimitDef] = []
        for r_item in removed:
            if r_item.file == path:
                parsed = parse_limit(r_item.text)
                if parsed is not None:
                    was_limits.append(parsed)

        for was_lim in was_limits:
            match_idx = next(
                (i for i, lim in enumerate(now_limits) if lim.name == was_lim.name),
                -1,
            )
            if match_idx < 0:
                flag("threshold-removed", path, was_lim.text)
                continue
            cur_lim = now_limits.pop(match_idx)
            both_numeric = bool(
                re.fullmatch(r"\d+(\.\d+)?", was_lim.value)
                and re.fullmatch(r"\d+(\.\d+)?", cur_lim.value)
            )
            if cur_lim.rest or not both_numeric:
                if cur_lim.rest or cur_lim.value != was_lim.value:
                    flag(
                        "threshold-changed",
                        path,
                        f"{was_lim.text}  ->  {cur_lim.text}",
                    )
            elif (
                was_lim.direction == "MIN"
                and float(cur_lim.value) < float(was_lim.value)
            ) or (
                was_lim.direction == "MAX"
                and float(cur_lim.value) > float(was_lim.value)
            ):
                flag(
                    "threshold-loosened",
                    path,
                    f"{was_lim.text}  ->  {cur_lim.text}",
                )

        base_names = [
            lim.name
            for raw in (old_text(path) or "").split("\n")
            if (lim := parse_limit(raw)) is not None
        ]
        for cur_lim in now_limits:
            if cur_lim.name in base_names:
                flag("threshold-reassigned", path, cur_lim.text)
        for a_item in added:
            if (
                a_item.file != path
                or not is_code(path, a_item.text)
                or parse_limit(a_item.text) is not None
            ):
                continue
            if any(
                re.search(
                    rf"\(\(\s*{re.escape(name)}\s*[-+*/%]?=(?!=)"
                    rf"|\b(let|read|printf\s+-v)\b.*\b{re.escape(name)}\b",
                    a_item.text,
                )
                for name in base_names
            ):
                flag("threshold-reassigned", path, a_item.text)

    # 5c. Gate script lines removed/changed (reported).
    taken_added: set[int] = set()
    for r_item in removed:
        if (
            not is_gate_script(r_item.file)
            or r_item.file in deleted_set
            or not is_code(r_item.file, r_item.text)
            or parse_limit(r_item.text) is not None
        ):
            continue
        r_trim = r_item.text.strip()
        twin_idx = next(
            (
                i
                for i, a_item in enumerate(added)
                if i not in taken_added
                and a_item.file == r_item.file
                and a_item.text.strip() == r_trim
            ),
            -1,
        )
        if twin_idx >= 0:
            taken_added.add(twin_idx)
        else:
            flag("gate-line-removed", r_item.file, r_item.text)

    # 5d. Added lines in gate scripts and test scripts.
    for item in added:
        if not (is_gate_script(item.file) or is_test_script(item.file)):
            continue
        if not is_code(item.file, item.text):
            continue
        if is_test_script(item.file) and EXPECTED_FAILURE.search(item.text):
            flag("expected-failure-added", item.file, item.text)
        disablers: tuple[re.Pattern[str], ...]
        if is_gate_script(item.file) and item.file.endswith(".sh"):
            disablers = (*DISABLERS, *SHELL_GATE_DISABLERS)
        elif is_gate_script(item.file) and item.file.endswith(".py"):
            disablers = (*DISABLERS, *PYTHON_GATE_DISABLERS)
        else:
            disablers = DISABLERS
        if any(pat.search(item.text) for pat in disablers):
            flag("check-disabled", item.file, item.text)

    # 5e. Mutation scope (MUTATION_TESTERS in scripts/check.sh).
    if "scripts/check.sh" in changed and new_text("scripts/check.sh") is not None:
        before_testers = parse_mutation_testers(old_text("scripts/check.sh"))
        for crate, now_list in parse_mutation_testers(
            new_text("scripts/check.sh")
        ).items():
            if crate not in before_testers:
                flag(
                    "mutation-scope-narrowed",
                    "scripts/check.sh",
                    f"{crate}: a new entry",
                )
            else:
                gone_testers = [t for t in before_testers[crate] if t not in now_list]
                if gone_testers:
                    flag(
                        "mutation-scope-narrowed",
                        "scripts/check.sh",
                        f"{crate}: {', '.join(gone_testers)} removed",
                    )

    # 5j. Lint levels on gate scripts' cargo/clippy/rustc lines.
    for path in (f for f in changed if is_gate_script(f)):
        if new_text(path) is None:
            continue
        was_flags = count_lint_flags(old_text(path), path)
        now_flags = count_lint_flags(new_text(path), path)
        for key in dict.fromkeys([*was_flags.keys(), *now_flags.keys()]):
            a_cnt = was_flags.get(key, 0)
            b_cnt = now_flags.get(key, 0)
            if (key.startswith("-D") and b_cnt < a_cnt) or (
                key.startswith("-A") and b_cnt > a_cnt
            ):
                flag("lint-weakened", path, f"{key}: {a_cnt} -> {b_cnt}")

    # 5f, 5f', 5g, 5h, 5i. Per-file config and manifest checks.
    for path in changed:
        now_content = new_text(path)
        if now_content is None:
            continue

        if is_tool_config(path):
            if old_text(path) is None:
                flag("tool-config-added", path, "file added")
            else:
                for a_item in added:
                    if a_item.file == path and is_code(path, a_item.text):
                        flag("tool-config-changed", path, a_item.text)

        if re.search(r"(^|/)\.?clippy\.toml$", path):
            for r_item in removed:
                if (
                    r_item.file == path
                    and is_code(path, r_item.text)
                    and re.search(r"disallowed-|\bpath\s*=", r_item.text)
                ):
                    flag("clippy-rule-removed", path, r_item.text)

        if path == "deny.toml":
            before_items = toml_items(old_text(path))
            after_items = toml_items(now_content)

            for a_it in after_items:
                rule_name = deny_list_rule(a_it)
                if (
                    rule_name
                    and rule_name != "none"
                    and has_word(a_it)
                    and not any(same_toml_item(a_it, b_it) for b_it in before_items)
                ):
                    flag(rule_name, path, a_it.line)

            for b_it in before_items:
                setting = (
                    bool(
                        re.match(
                            r"^(advisories|sources|licenses|bans)(\.|$)", b_it.table
                        )
                    )
                    and deny_list_rule(b_it) is None
                    and not (b_it.table == "bans" and b_it.key == "deny")
                    and has_word(b_it)
                )
                if setting and not any(
                    same_toml_item(a_it, b_it) for a_it in after_items
                ):
                    flag("deny-setting-changed", path, b_it.line)

            allowed_wrappers = parse_deny_wrappers(after_items)
            for crate, was_w in parse_deny_wrappers(before_items).items():
                if crate not in allowed_wrappers:
                    flag("wrappers-widened", path, f"{crate}: entry removed")
                else:
                    extra_w = list(
                        dict.fromkeys(
                            w for w in allowed_wrappers[crate] if w not in was_w
                        )
                    )
                    if extra_w:
                        flag(
                            "wrappers-widened",
                            path,
                            f"{crate}: {', '.join(extra_w)} added",
                        )

        if is_manifest(path):
            before_lints = manifest_lints(old_text(path))
            after_lints = manifest_lints(now_content)
            for lint_path, was_line in before_lints.items():
                cur_line = after_lints.get(lint_path)
                if cur_line is None:
                    flag("lint-removed", path, was_line)
                elif lint_level(cur_line) < lint_level(was_line) or (
                    lint_level(was_line) < 0 and cur_line != was_line
                ):
                    flag("lint-weakened", path, f"{was_line}  ->  {cur_line}")
            for lint_path, cur_line in after_lints.items():
                if lint_path not in before_lints and lint_level(cur_line) == 0:
                    flag("lint-weakened", path, cur_line)

        if path == "rust-toolchain.toml":
            old_tc = old_text(path)
            if old_tc is not None:
                old_ch = ",".join(toolchain_vals(old_tc, "channel"))
                now_ch = ",".join(toolchain_vals(now_content, "channel"))
                if old_ch != now_ch:
                    flag("toolchain-changed", path, f"channel {old_ch}  ->  {now_ch}")
            now_comps = toolchain_vals(now_content, "components")
            gone_comps = [
                c for c in toolchain_vals(old_tc, "components") if c not in now_comps
            ]
            if gone_comps:
                flag(
                    "toolchain-changed",
                    path,
                    f"components removed: {', '.join(gone_comps)}",
                )

    # 5k. Workflow linters' suppressions.
    for path in (f for f in changed if f in LINTER_CONFIGS):
        if old_text(path) is None:
            flag("linter-config-changed", path, "file added")
        elif path in deleted_set:
            flag("linter-config-changed", path, "file deleted")
        else:
            for a_item in added:
                if a_item.file == path and is_code(path, a_item.text):
                    flag("linter-config-changed", path, a_item.text)
            for r_item in removed:
                if r_item.file == path and is_code(path, r_item.text):
                    flag("linter-config-changed", path, r_item.text)

    for item in added:
        if item.file.startswith(".github/") and ZIZMOR_IGNORE.search(item.text):
            flag("zizmor-ignore-added", item.file, item.text)

    # 6. Reported findings (ADR-029): printed for reviewer, never blocking.
    reported = [f for f in findings if f.rule in REPORTED_RULES]
    findings = [f for f in findings if f.rule not in REPORTED_RULES]
    if reported:
        print(
            f"floor-guard: {len(reported)} finding(s) for the code reviewer to judge (not blocking):"
        )
        for rep in reported:
            print(f"  [{rep.rule}] {rep.file}: {rep.text}")

    # 7. Approved exceptions (ADR-029).
    messages = git(["log", "--format=%B", f"{merge_base}..HEAD"])
    if messages is None:
        bail(f"could not read the commit messages after {merge_base}")
    env_approved = os.environ.get("FLOOR_APPROVED", "")
    approval_lines = [
        line.rstrip()
        for line in (messages.split("\n") + env_approved.split("\n"))
        if re.match(r"^\s*Floor-approved:", line)
    ]
    approved: list[ApprovedFinding] = []
    malformed: list[str] = []
    for line in approval_lines:
        m_app = APPROVAL_RE.match(line)
        if not m_app or m_app.group(1) in REPORTED_RULES:
            malformed.append(line)
            continue
        before_count = len(approved)
        for i in range(len(findings) - 1, -1, -1):
            if findings[i].rule == m_app.group(1) and findings[i].file == m_app.group(
                2
            ):
                matched_f = findings.pop(i)
                approved.insert(
                    0,
                    ApprovedFinding(
                        rule=matched_f.rule,
                        file=matched_f.file,
                        text=matched_f.text,
                        line=line,
                    ),
                )
        if len(approved) == before_count:
            print(f"floor-guard: an approval that covers no finding: {line}")

    for line in malformed:
        flag("approval-malformed", "Floor-approved", line)

    if approved:
        print(
            f"floor-guard: {len(approved)} blocking finding(s) the maintainer approved:"
        )
        for app in approved:
            print(f"  approved [{app.rule}] {app.file}: {app.text}\n      {app.line}")

    if not findings:
        print("floor-guard: clean")
        return 0

    print(f"floor-guard: {len(findings)} floor violation(s):", file=sys.stderr)
    for finding in findings:
        print(f"  [{finding.rule}] {finding.file}: {finding.text}", file=sys.stderr)
    if any(f.rule == "rule-removed" for f in findings):
        print(
            "\nA rule-removed finding can also mean the rule's label changed: "
            "rename a rule in one commit and change its thresholds in another.",
            file=sys.stderr,
        )
    if any(f.rule == "threshold-removed" for f in findings):
        print(
            "\nA threshold-removed finding can also mean a number gained or lost "
            "its direction words: compare the two lines before assuming a threshold was deleted.",
            file=sys.stderr,
        )
    print(
        "\nEach is a move that lowers the bar. Fix the code. An exception needs the "
        "maintainer's approval: ask first, then carry "
        '"Floor-approved: <rule> <path> — <reason> (the maintainer, <date>)" '
        "in the commit message, and in FLOOR_APPROVED until it is committed (ADR-029).",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
