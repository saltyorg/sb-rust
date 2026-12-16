"""Tests for .claude/hooks/reviewer-guidelines.sh."""

from __future__ import annotations

import json
import os
import subprocess  # nosec B404 # test runs reviewer-guidelines.sh with stubbed curl
import tempfile
import time
import unittest
from pathlib import Path

from harness import REPO_ROOT, SCRATCH_BASE_ENV


class ReviewerGuidelinesHookTest(unittest.TestCase):
    def test_https_only_cache_preserved_and_no_temp_left(self) -> None:
        hook = REPO_ROOT / ".claude" / "hooks" / "reviewer-guidelines.sh"
        with tempfile.TemporaryDirectory(prefix="reviewer-guidelines-") as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            curl_stub = bin_dir / "curl"
            curl_stub.write_text(
                "#!/bin/sh\n"
                'printf \'%s\\n\' "$@" >"$CURL_ARGS"\n'
                'o=; p=; for a in "$@"; do [ "$p" = -o ] && o=$a; p=$a; done\n'
                'printf \'%s\' "$CURL_BODY" >"$o"\n'
                'exit "$CURL_STATUS"\n',
                encoding="utf-8",
            )
            curl_stub.chmod(0o755)

            project = root / "project"
            cache_dir = project / "target" / "agent-guides"
            cache = cache_dir / "ms-rust-guidelines.txt"
            args_file = root / "args"

            def hook_run(body: str, status: int) -> subprocess.CompletedProcess[str]:
                env = {
                    **SCRATCH_BASE_ENV,
                    "HOME": tmp,
                    "PATH": f"{bin_dir}:{os.environ.get('PATH', '')}",
                    "CLAUDE_PROJECT_DIR": str(project),
                    "CURL_ARGS": str(args_file),
                    "CURL_BODY": body,
                    "CURL_STATUS": str(status),
                }
                return subprocess.run(  # nosec B603 B607 # runs hook under umask 022
                    ["bash", "-c", 'umask 022; exec bash "$0"', str(hook)],
                    env=env,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    check=False,
                )

            good = (
                "# Pragmatic Rust Guidelines\nM-DESIGN-FOR-AI: an invented guideline\n"
            )
            res = hook_run(good, 0)
            self.assertEqual(res.returncode, 0, res.stderr)
            args = args_file.read_text(encoding="utf-8").splitlines()
            for flag, value in (("--proto", "=https"), ("--proto-redir", "=https")):
                self.assertIn(flag, args, " ".join(args))
                self.assertEqual(args[args.index(flag) + 1], value, " ".join(args))
            self.assertIn("--max-time", args, " ".join(args))
            self.assertIn("--connect-timeout", args, " ".join(args))
            self.assertEqual(cache.read_text(encoding="utf-8"), good)
            self.assertEqual(cache.stat().st_mode & 0o777, 0o644)
            self.assertEqual(
                [p.name for p in cache_dir.iterdir()], ["ms-rust-guidelines.txt"]
            )
            ctx = json.loads(res.stdout)["hookSpecificOutput"]["additionalContext"]
            self.assertRegex(ctx, r"Read .*ms-rust-guidelines\.txt")

            week_ago = time.time() - 8 * 24 * 3600
            for body, status in (
                ("<html>a portal</html>", 0),
                ("", 22),
                ("# Pragmatic Rust Guidelines\nM-", 28),
            ):
                os.utime(cache, (week_ago, week_ago))
                again = hook_run(body, status)
                self.assertEqual(again.returncode, 0, again.stderr)
                self.assertEqual(cache.read_text(encoding="utf-8"), good, body)
                self.assertEqual(
                    [p.name for p in cache_dir.iterdir()],
                    ["ms-rust-guidelines.txt"],
                    body,
                )


if __name__ == "__main__":
    unittest.main()
