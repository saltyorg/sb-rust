"""Tests for scripts/check-commit-messages.sh."""

from __future__ import annotations

import subprocess  # nosec B404 # test invokes git and bash scripts
import tempfile
import unittest
from pathlib import Path

from harness import SCRATCH_BASE_ENV, SCRIPTS_DIR, _git


def _msg_run(
    commits: list[str | dict[str, str]],
    extra_env: dict[str, str] | None = None,
    *,
    after: str = "HEAD",
) -> tuple[int, str]:
    with tempfile.TemporaryDirectory(prefix="commit-messages-") as tmp:
        root = Path(tmp)
        scratch = {
            **SCRATCH_BASE_ENV,
            "HOME": tmp,
            "XDG_CONFIG_HOME": tmp,
            **(extra_env or {}),
        }
        ident = ("-c", "user.name=test", "-c", "user.email=test")
        _git(root, scratch, "init", "-q", "-b", "main")
        _git(
            root, scratch, *ident, "commit", "-q", "--allow-empty", "-m", "chore: base"
        )
        base = _git(root, scratch, "rev-parse", "HEAD").strip()
        for entry in commits:
            if isinstance(entry, str):
                _git(
                    root, scratch, *ident, "commit", "-q", "--allow-empty", "-m", entry
                )
                continue
            _git(root, scratch, "checkout", "-q", "-b", "side")
            _git(
                root,
                scratch,
                *ident,
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "feat: a side change",
            )
            _git(root, scratch, "checkout", "-q", "main")
            _git(
                root,
                scratch,
                *ident,
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "feat: a main change",
            )
            _git(
                root,
                scratch,
                *ident,
                "merge",
                "-q",
                "--no-ff",
                "-m",
                entry["merge"],
                "side",
            )
            _git(root, scratch, "branch", "-q", "-D", "side")
        proc = subprocess.run(  # nosec B603 B607 # runs check-commit-messages.sh
            ["bash", str(SCRIPTS_DIR / "check-commit-messages.sh"), base, after],
            cwd=root,
            env=scratch,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return proc.returncode, proc.stdout + proc.stderr


def _review_run(files: list[str], message: str) -> tuple[int, str]:
    with tempfile.TemporaryDirectory(prefix="commit-review-") as tmp:
        root = Path(tmp)
        scratch = {**SCRATCH_BASE_ENV, "HOME": tmp, "XDG_CONFIG_HOME": tmp}
        ident = ("-c", "user.name=test", "-c", "user.email=test")
        _git(root, scratch, "init", "-q", "-b", "main")
        script_dst = root / "scripts" / "check-commit-messages.sh"
        script_dst.parent.mkdir(parents=True, exist_ok=True)
        script_dst.write_text(
            (SCRIPTS_DIR / "check-commit-messages.sh").read_text(encoding="utf-8"),
            encoding="utf-8",
        )
        _git(root, scratch, "add", "-A")
        _git(root, scratch, *ident, "commit", "-q", "-m", "chore: base")
        for rel in files:
            target = root / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("x\n", encoding="utf-8")
        _git(root, scratch, "add", "-A")
        _git(root, scratch, *ident, "commit", "-q", "--allow-empty", "-m", message)
        proc = subprocess.run(  # nosec B603 B607 # runs check-commit-messages.sh
            ["bash", str(SCRIPTS_DIR / "check-commit-messages.sh"), "HEAD~1", "HEAD"],
            cwd=root,
            env=scratch,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return proc.returncode, proc.stdout + proc.stderr


class CheckCommitMessagesTest(unittest.TestCase):
    def _accepted(self, commits: list[str | dict[str, str]]) -> None:
        status, output = _msg_run(commits)
        self.assertEqual(status, 0, output)

    def _rejected(self, commits: list[str | dict[str, str]], pattern: str) -> None:
        status, output = _msg_run(commits)
        self.assertEqual(status, 1, output)
        self.assertRegex(output, pattern)

    def test_unreadable_and_empty_ranges(self) -> None:
        for after in ("no-such-revision", "HEAD~5"):
            status, out = _msg_run(["feat: a change"], after=after)
            self.assertEqual(status, 2, out)
            self.assertRegex(out, r"cannot list the commits")
            self.assertNotRegex(out, r"check-commit-messages: OK")
        status, out = _msg_run([], after="HEAD")
        self.assertEqual(status, 0, out)
        self.assertRegex(out, r"check-commit-messages: OK")

    def test_merge_subjects(self) -> None:
        self._rejected(["Merge the two readers"], r"Merge the two readers")
        self._accepted([{"merge": "Merge branch 'side'"}])

    def test_first_letter_lowercase(self) -> None:
        self._rejected(["fix: `Foo` reads the journal"], r"`Foo` reads the journal")
        self._rejected(['fix: "Fix" the quoting'], r'"Fix" the quoting')
        self._rejected(["fix: 2 Fix the readers"], r"2 Fix the readers")
        self._rejected(["fix: Fix the reader"], r"Fix the reader")
        self._accepted(
            [
                "fix: fix the `Foo` reader",
                "docs: close ADR-001",
                "build: add `--locked`",
                "fix: `foo` reads Rust files",
            ]
        )

    def test_floor_approved_format(self) -> None:
        ok = "Floor-approved: threshold-loosened scripts/check.sh — the floor the tree measures (the maintainer, 2026-11-24)"
        self._accepted(
            [
                f"build: lower it\n\n{ok}",
                f"build: lower two\n\n{ok}\n{ok.replace('scripts/check.sh', 'deny.toml')}",
            ]
        )
        for bad in (
            ok.replace(" (the maintainer, 2026-11-24)", ""),
            ok.replace("the maintainer", "an agent"),
            ok.replace(" — ", " - "),
            ok.replace("2026-11-24", "24.11.2026"),
            "Floor-approved: threshold-loosened",
            f"  {ok}",
        ):
            self._rejected(
                [f"build: lower it\n\n{bad}"], r"Malformed 'Floor-approved:' line"
            )

    def test_scope_ascii_rules(self) -> None:
        self._rejected(["fix(B): an upper-case scope"], r"upper-case scope")
        self._accepted(["fix(term-ui2): a scope with a digit"])

    def test_locale_invariance_scope_and_length(self) -> None:
        probe = subprocess.run(  # nosec B603 B607 # tests host bash locale collation
            ["bash", "-c", "[[ é =~ ^[a-z]$ ]]"],
            env={**SCRATCH_BASE_ENV, "LC_ALL": "en_US.UTF-8"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=False,
        )
        if probe.returncode != 0:
            self.skipTest(
                "en_US.UTF-8 is not installed or does not collate é inside a-z"
            )
        for locale in ("C", "en_US.UTF-8"):
            status, out = _msg_run(["fix(é): an accented scope"], {"LC_ALL": locale})
            self.assertEqual(status, 1, f"{locale}: {out}")
            status, out = _msg_run(["fix: a" + "é" * 50], {"LC_ALL": locale})
            self.assertEqual(status, 1, f"{locale}: {out}")
            status, out = _msg_run(["fix: " + "é" * 49 + "a"], {"LC_ALL": locale})
            self.assertEqual(status, 0, f"{locale}: {out}")

    def test_locale_invariance_first_letter(self) -> None:
        probe = subprocess.run(  # nosec B603 B607 # tests host bash locale collation
            ["bash", "-c", "[[ Ü =~ ^[A-Z]$ ]]"],
            env={**SCRATCH_BASE_ENV, "LC_ALL": "en_US.UTF-8"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=False,
        )
        if probe.returncode != 0:
            self.skipTest(
                "en_US.UTF-8 is not installed or does not collate Ü inside A-Z"
            )
        for locale in ("C", "C.UTF-8", "en_US.UTF-8"):
            status, out = _msg_run(["fix: Ünicode names"], {"LC_ALL": locale})
            self.assertEqual(status, 0, f"{locale}: {out}")

    def test_length_and_trailing_period(self) -> None:
        self._rejected(["fix: end with a period."], r"end with a period")
        self._rejected(["fix: ."], r"fix: \.")
        self._rejected(["fix: ,;"], r"fix: ,;")
        self._accepted(["build: 1.2.3", "build: 42"])
        self._rejected(["fix:  two spaces"], r"two spaces")
        self._rejected(["fix: " + "a" * 101], r"Not a Conventional Commit")
        self._accepted(["fix: " + "a" * 100, "fix: a"])

    def test_review_line_docs_and_tasks_only(self) -> None:
        for files, msg in (
            (["docs/specs/x.md", "tasks/todo.md"], "docs: note it"),
            (
                ["docs/x.md", "CONSTRAINTS.md"],
                "docs: note it\n\nReview: none, a test fixture",
            ),
        ):
            status, out = _review_run(files, msg)
            self.assertEqual(status, 0, out)
        for files, msg in (
            (["docs/x.md", "CONSTRAINTS.md"], "docs: note it"),
            (["scripts/x.sh"], "build: add it"),
            (["CLAUDE.md"], "docs: change the rules"),
            (["docs-extra/x.md"], "docs: note it"),
            (["crates/foo/docs/x.md"], "docs: note it"),
            ([], "chore: nothing"),
        ):
            status, out = _review_run(files, msg)
            self.assertEqual(status, 1, out)
            self.assertRegex(out, r"Missing 'Review:' line")

    def test_non_ascii_paths_read_as_is(self) -> None:
        status, out = _review_run(["docs/café.md"], "docs: note it")
        self.assertEqual(status, 0, out)
        status, out = _review_run(
            ["crates/foo/src/café.rs"], "fix: read it\n\nReview: none, a test fixture"
        )
        self.assertEqual(status, 1, out)
        self.assertRegex(out, r"Missing 'Library-check:' line")


if __name__ == "__main__":
    unittest.main()
