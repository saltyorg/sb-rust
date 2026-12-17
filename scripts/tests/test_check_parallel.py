"""Tests for scripts/check.sh's parallel lanes (par_start, par_wait_all)."""

from __future__ import annotations

import re
import subprocess  # nosec B404 # runs check.sh's lane functions in bash
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).resolve().parents[1] / "check.sh"


def _lane_functions() -> str:
    """check.sh's lane state and functions, without the rest of the script."""
    text = CHECK.read_text()
    start = text.index("declare -A par_pid=()")
    end = re.search(r"^# On exit:", text, re.MULTILINE)
    if end is None:
        raise AssertionError("check.sh has no '# On exit:' line after its lanes")
    return text[start : end.start()]


def _run(body: str) -> subprocess.CompletedProcess[str]:
    """Runs the lane functions and `body` under check.sh's shell options."""
    script = (
        "set -euo pipefail\nshopt -s inherit_errexit\n"
        "group_stop() { :; }\nrehearsals_stop() { :; }\n" + _lane_functions() + body
    )
    with tempfile.TemporaryDirectory() as tmp:
        return subprocess.run(  # nosec B603 B607 # fixed bash argv, script built here
            ["bash", "-c", script],
            capture_output=True,
            text=True,
            timeout=60,
            env={"PATH": "/usr/bin:/bin", "TMPDIR": tmp},
            check=False,
        )


# Until bash has reaped the named lanes: kill -0 fails once a lane is gone
# (a lane bash reaped outside `wait -n` is the case under test).
REAPED = 'for n in {names}; do while kill -0 "${{par_pid[$n]}}" 2>/dev/null; do sleep 0.05; done; done\n'

# Until each named lane has printed its "started" line: a lane cancelled
# before that has nothing in its log to look for.
STARTED = 'for n in {names}; do until grep -q started "${{par_log[$n]}}"; do sleep 0.05; done; done\n'


class ParallelLanesTest(unittest.TestCase):
    def test_fail_fast_cancels_after_a_lane_ended_outside_the_wait(self) -> None:
        # A lane fails before the wait starts while the others still run:
        # the others are cancelled, the run ends with the failure's status,
        # and every lane's log is printed.
        res = _run(
            "fails() { echo 'the failing lane'; return 3; }\n"
            'slow() { echo "slow $1 started"; sleep 5; echo "slow $1 finished"; }\n'
            "par_start a fails\n"
            "for i in 1 2 3; do par_start s$i slow $i; done\n"
            + REAPED.format(names="a")
            + STARTED.format(names="s1 s2 s3")
            + "st=0; par_wait_all --fail-fast a s1 s2 s3 || st=$?\n"
            'echo "status $st"\n'
        )
        self.assertNotIn("unbound variable", res.stderr)
        self.assertIn("the failing lane", res.stdout)
        self.assertIn("slow 3 started", res.stdout)
        self.assertNotIn("finished", res.stdout)
        self.assertIn("status 3", res.stdout)

    def test_all_keeps_each_status_when_lanes_end_together(self) -> None:
        # Every lane ended before the wait starts: each status is kept, and
        # the first failure in NAME order is the run's status.
        res = _run(
            "ok() { :; }\nbad() { return 5; }\nworse() { return 7; }\n"
            "for i in 1 2 3; do par_start o$i ok; done\n"
            "par_start b bad\npar_start c worse\n"
            + REAPED.format(names="o1 o2 o3 b c")
            + "st=0; par_wait_all --all o1 o2 b o3 c || st=$?\n"
            'echo "status $st"\n'
        )
        self.assertNotIn("unbound variable", res.stderr)
        self.assertIn("status 5", res.stdout)


if __name__ == "__main__":
    unittest.main()
