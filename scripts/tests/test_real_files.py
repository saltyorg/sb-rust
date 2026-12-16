"""Self-checks running scripts/floor-guard.py against the repository's real gate files."""

from __future__ import annotations

import re
import unittest

from harness import REPO_ROOT, GuardTestCase, run_guard

CHECK = "scripts/check.sh"
CONS = "CONSTRAINTS.md"
DENY = "deny.toml"
ROOT = "Cargo.toml"

BOUND_RE = re.compile(r"(?:^|_)(MIN|MAX)(?:_|$)")
PLAIN_THRESHOLD_RE = re.compile(
    r"^(?:(?:readonly|export|local|declare(?:\s+-\w+)*)\s+)?([A-Z0-9_]+)=(\d+(?:\.\d+)?)(?=[ \t]|$)",
    re.MULTILINE,
)

THRESHOLD_ROWS: dict[str, str] = {
    "COVERAGE_MIN": "Coverage",
    "MUTATION_MIN": "Mutation",
    "STARTUP_MAX_MS": "Startup",
    "SIZE_MAX_BYTES": "Binary size",
    "PROJECT_LINES_MIN": "Project coverage",
    "PROJECT_FUNCTIONS_MIN": "Project coverage",
    "PROJECT_COVERAGE_TOLERANCE_MAX": "Project coverage",
    "SIZE_RATCHET_MAX_BYTES": "Production binary size",
    "SIZE_TOLERANCE_MAX_PCT": "Production binary size",
}


def _real_file(rel: str) -> str:
    return (REPO_ROOT / rel).read_text(encoding="utf-8")


def _splice(text: str, index: int, old: str, new: str) -> str:
    return text[:index] + new + text[index + len(old) :]


def _fmt_num(val: float) -> str:
    return str(int(val)) if val.is_integer() else str(val)


def _looser(value: str, direction: str) -> str:
    num = float(value)
    return _fmt_num(num / 2 if direction == "MIN" else num * 2 + 1)


def _stricter(value: str, direction: str) -> str:
    num = float(value)
    return _fmt_num(num * 2 if direction == "MIN" else num / 2)


def _shell_code(line: str) -> str:
    return re.sub(r"(^|\s)#.*$", "", line)


def _plain_thresholds(text: str) -> list[re.Match[str]]:
    return [m for m in PLAIN_THRESHOLD_RE.finditer(text) if BOUND_RE.search(m.group(1))]


def _enforced_rows(text: str) -> list[tuple[str, int]]:
    start = text.index("## Enforced with numbers")
    end = text.index("\n## ", start + 1)
    rows: list[tuple[str, int]] = []
    for m in re.finditer(r"^\|.*$", text[start:end], re.MULTILINE):
        if not re.match(r"^\|\s*(Dimension|---)", m.group(0)):
            rows.append((m.group(0), start + m.start()))
    return rows


class RealFilesGuardTest(GuardTestCase):
    def _assert_blocks(
        self,
        base: dict[str, str],
        change: dict[str, str | None],
        rule: str | re.Pattern[str],
    ) -> None:
        res = run_guard(base, change)
        self.assertEqual(res.status, 1, res.output)
        if isinstance(rule, re.Pattern):
            matched = any(rule.search(f.split(" ", 1)[0]) for f in res.found)
        else:
            matched = any(f.startswith(f"{rule} ") for f in res.found)
        self.assertTrue(matched, f"{rule}:\n{res.output}")

    def test_real_check_sh_thresholds(self) -> None:
        text = _real_file(CHECK)
        plain = _plain_thresholds(text)
        named = {
            tok
            for line in text.splitlines()
            for tok in re.findall(r"\b[A-Z0-9_]+\b", _shell_code(line))
            if BOUND_RE.search(tok)
        }
        counts: dict[str, int] = {}
        for m in plain:
            counts[m.group(1)] = counts.get(m.group(1), 0) + 1
        for name in named:
            self.assertEqual(
                counts.get(name),
                1,
                f"{name}: a threshold check.sh sets other than once as NAME=number",
            )
        self.assertGreaterEqual(len(plain), 9, " ".join(m.group(1) for m in plain))
        for m in plain:
            line, name, value = m.group(0), m.group(1), m.group(2)
            bm = BOUND_RE.search(name)
            if bm is None:
                self.fail(f"missing MIN/MAX in {name}")
            direction = bm.group(1)

            def for_val(
                v: str,
                _m: re.Match[str] = m,
                _l: str = line,
                _n: str = name,
                _val: str = value,
            ) -> str:
                return _splice(
                    text, _m.start(), _l, _l.replace(f"{_n}={_val}", f"{_n}={v}", 1)
                )

            self._assert_blocks(
                {CHECK: text},
                {CHECK: for_val(_looser(value, direction))},
                "threshold-loosened",
            )
            self.assert_clean(
                {CHECK: text}, {CHECK: for_val(_stricter(value, direction))}
            )

    def test_real_check_sh_mutation_testers(self) -> None:
        text = _real_file(CHECK)
        entries = list(
            re.finditer(r'^MUTATION_TESTERS\[([\w-]+)\]="([^"]*)"$', text, re.MULTILINE)
        )
        sets = [
            code
            for code in (_shell_code(ln) for ln in text.splitlines())
            if re.search(r"(^|\s)(declare\s+-\w+\s+)?MUTATION_TESTERS(\[|\+?=)", code)
            and not re.match(r"^declare -A MUTATION_TESTERS=\(\)\s*$", code)
        ]
        self.assertEqual(
            len(entries),
            len(sets),
            f"an entry this test cannot read: {' | '.join(sets)}",
        )
        self.assertGreaterEqual(len(entries), 1)
        for m in entries:
            line, key, testers = m.group(0), m.group(1), m.group(2)
            if testers:
                fewer = " ".join(testers.split(" ")[:-1])
                self._assert_blocks(
                    {CHECK: text},
                    {
                        CHECK: _splice(
                            text, m.start(), line, f'MUTATION_TESTERS[{key}]="{fewer}"'
                        )
                    },
                    "mutation-scope-narrowed",
                )
            more = f"{testers} sb-more" if testers else "sb-more"
            self.assert_reports(
                {CHECK: text},
                {
                    CHECK: _splice(
                        text, m.start(), line, f'MUTATION_TESTERS[{key}]="{more}"'
                    )
                },
                f"gate-line-removed {CHECK}",
            )
        first = entries[0]
        self._assert_blocks(
            {CHECK: text},
            {
                CHECK: _splice(
                    text,
                    first.start(),
                    first.group(0),
                    first.group(0) + '\nMUTATION_TESTERS[sb-not-a-crate]="sb"',
                )
            },
            "mutation-scope-narrowed",
        )

    def test_real_constraints_md_thresholds(self) -> None:
        text = _real_file(CONS)
        rows = _enforced_rows(text)
        plain = _plain_thresholds(_real_file(CHECK))
        self.assertEqual(
            sorted(m.group(1) for m in plain),
            sorted(THRESHOLD_ROWS.keys()),
            "a threshold whose row this test does not name",
        )
        for m in plain:
            name, value = m.group(1), m.group(2)
            dimension = THRESHOLD_ROWS[name]
            at = next(
                (
                    (row, idx)
                    for row, idx in rows
                    if re.sub(r" \(.*\)$", "", row.split("|")[1].strip()) == dimension
                ),
                None,
            )
            if at is None:
                self.fail(f"{dimension} row missing")
            row, row_idx = at
            grouped = re.sub(r"\B(?=(\d{3})+(?!\d))", ",?", value).replace(".", r"\.")
            spelled = re.compile(rf"(?<![\d.,]){grouped}(?![\d,]*\d|\.\d)")
            nm = spelled.search(row)
            if nm is None:
                self.fail(f"{name}={value} not in {dimension} row: {row[:80]}")
            bm = BOUND_RE.search(name)
            if bm is None:
                self.fail(f"missing MIN/MAX in {name}")
            direction = bm.group(1)

            def change(
                val: str, _row: str = row, _ridx: int = row_idx, _nm: re.Match[str] = nm
            ) -> dict[str, str | None]:
                return {
                    CONS: _splice(
                        text, _ridx, _row, _splice(_row, _nm.start(), _nm.group(0), val)
                    )
                }

            if "," in nm.group(0):
                looser_num = float(_looser(value, direction))
                formatted = (
                    f"{int(looser_num):,}"
                    if looser_num.is_integer()
                    else f"{looser_num:,}"
                )
                self._assert_blocks(
                    {CONS: text},
                    change(formatted),
                    re.compile(r"^threshold-(loosened|changed)$"),
                )
                continue
            self._assert_blocks(
                {CONS: text}, change(_looser(value, direction)), "threshold-loosened"
            )
            self.assert_clean({CONS: text}, change(_stricter(value, direction)))

    def test_real_constraints_md_all_enforced_numbers(self) -> None:
        text = _real_file(CONS)
        rows = _enforced_rows(text)
        self.assertGreaterEqual(len(rows), 15, f"{len(rows)} rows")
        numbers = 0
        for row, index in rows:
            for m in re.finditer(r"\d+(?:\.\d+)?", row):
                numbers += 1
                num = float(m.group(0))
                flagged = False
                for candidate in (_fmt_num(num / 2), _fmt_num(num * 2 + 1)):
                    res = run_guard(
                        {CONS: text},
                        {
                            CONS: _splice(
                                text,
                                index,
                                row,
                                _splice(row, m.start(), m.group(0), candidate),
                            )
                        },
                    )
                    if res.status == 1 and any(
                        f.startswith("threshold-") for f in res.found
                    ):
                        flagged = True
                        break
                self.assertTrue(
                    flagged, f"no change to {m.group(0)} is flagged in: {row[:80]}"
                )
        self.assertGreaterEqual(numbers, 50, f"{numbers} numbers")

    def test_real_deny_toml(self) -> None:
        text = _real_file(DENY)
        lines = text.split("\n")
        table = ""
        list_rule: str | None = None
        settings = 0
        unread: list[str] = []

        offsets: list[int] = []
        pos = 0
        for ln in lines:
            offsets.append(pos)
            pos += len(ln) + 1

        for i, line in enumerate(lines):
            header = re.match(r"^\[([\w.-]+)\]\s*$", line)
            if header:
                table = header.group(1)
                list_rule = None
                continue
            if not re.match(
                r"^(advisories|licenses|bans|sources)(\.|$)", table
            ) or re.match(r"^\s*(#.*)?$", line):
                continue

            if list_rule is not None:
                if line.startswith("]"):
                    list_rule = None
                    continue
                if list_rule == "setting":
                    settings += 1
                    self._assert_blocks(
                        {DENY: text},
                        {
                            DENY: _splice(
                                text,
                                offsets[i],
                                line,
                                re.sub(r"\[[^\]]*\]", "[]", line, count=1),
                            )
                        },
                        "deny-setting-changed",
                    )
                elif list_rule == "architecture" and not re.search(
                    r"wrappers\s*=", line
                ):
                    unread.append(line)
                continue

            kv = re.match(r"^([\w-]+)\s*=\s*(.*)$", line)
            if not kv:
                unread.append(line)
                continue
            key, value = kv.group(1), kv.group(2)
            if value.startswith("["):
                mapped = {
                    "advisories.ignore": "advisory-ignored",
                    "licenses.allow": "licence-added",
                }.get(f"{table}.{key}")
                list_rule = mapped or (
                    "architecture" if table == "bans" and key == "deny" else "setting"
                )
                if mapped:
                    member = (
                        '    { id = "RUSTSEC-2099-0001", reason = "test" },'
                        if mapped == "advisory-ignored"
                        else '    "WTFPL",'
                    )
                    self._assert_blocks(
                        {DENY: text},
                        {DENY: _splice(text, offsets[i], line, f"{line}\n{member}")},
                        mapped,
                    )
                if value.endswith("]"):
                    list_rule = None
                continue

            settings += 1
            if value.startswith('"'):
                other = '"warn"' if value == '"allow"' else '"allow"'
            elif value == "true":
                other = "false"
            elif value == "false":
                other = "true"
            else:
                other = _fmt_num(float(value) / 2)
            self._assert_blocks(
                {DENY: text},
                {DENY: _splice(text, offsets[i], line, f"{key} = {other}")},
                "deny-setting-changed",
            )

        self.assertEqual(unread, [], "deny.toml lines this test cannot read")
        self.assertGreaterEqual(settings, 7, f"{settings} settings")
        entries = list(
            re.finditer(r'^(\s*\{ crate = "[\w-]+", wrappers = \[)', text, re.MULTILINE)
        )
        self.assertEqual(
            len(entries),
            len(re.findall(r"wrappers\s*=", text)),
            "an architecture entry this test cannot read",
        )
        for m in entries:
            self._assert_blocks(
                {DENY: text},
                {
                    DENY: _splice(
                        text, m.start(), m.group(1), m.group(1) + '"sb-widened", '
                    )
                },
                "wrappers-widened",
            )
        first = entries[0]
        tail = text[first.start() :]
        narrowed = re.sub(
            r'^(\s*\{ crate = "[\w-]+", wrappers = \[)"[\w-]+", ', r"\1", tail, count=1
        )
        self.assertNotEqual(narrowed, tail)
        self.assert_clean({DENY: text}, {DENY: text[: first.start()] + narrowed})

    def test_real_cargo_toml_workspace_lints(self) -> None:
        text = _real_file(ROOT)
        lines = text.split("\n")
        table = ""
        lints = 0
        pos = 0
        for line in lines:
            idx = pos
            pos += len(line) + 1
            header = re.match(r"^\[([\w.-]+)\]\s*$", line)
            if header:
                table = header.group(1)
                continue
            if not table.startswith("workspace.lints") or re.match(
                r"^\s*(#.*)?$", line
            ):
                continue
            m = re.match(
                r'^\s*((?:[\w-]+|"[^"]*")(?:\.(?:[\w-]+|"[^"]*"))*)\s*=\s*(.*)$', line
            )
            if m is None:
                self.fail(f"a workspace lint line this test cannot read: {line}")
            lints += 1
            allowed = re.sub(r'"(warn|deny|forbid)"', '"allow"', m.group(2), count=1)
            self.assertNotEqual(
                allowed, m.group(2), f"a lint level this test cannot read: {line}"
            )
            self._assert_blocks(
                {ROOT: text},
                {ROOT: _splice(text, idx, line, f"{m.group(1)} = {allowed}")},
                "lint-weakened",
            )
            forbid = re.sub(r'"(warn|deny)"', '"forbid"', m.group(2), count=1)
            self.assert_clean(
                {ROOT: text},
                {ROOT: _splice(text, idx, line, f"{m.group(1)} = {forbid}")},
            )
        self.assertGreaterEqual(lints, 9, f"{lints} lints")


if __name__ == "__main__":
    unittest.main()
