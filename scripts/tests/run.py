#!/usr/bin/env python3
"""Parallel stdlib unittest runner for scripts/tests/ (ADR-041).

Usage:
  python3 scripts/tests/run.py [filter ...]
  SB_SCRIPT_TEST_JOBS=16 python3 scripts/tests/run.py

Discovers all test_*.py modules under scripts/tests/, flattens them to
individual TestCase instances, and executes them concurrently in a thread pool
(each test operates in its own scratch directory and subprocesses, releasing
the GIL during subprocess waits; tests should use setUp/tearDown rather than
class/module fixtures). Zero third-party dependencies.
"""

from __future__ import annotations

import os
import sys
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path


def _cgroup_cpu_limit() -> int | None:
    """Walk the process's cgroup v2 path to find the lowest finite cpu.max quota."""
    cgroup_root = Path("/sys/fs/cgroup")
    if not cgroup_root.is_dir():
        return None
    rel = ""
    try:
        for line in Path("/proc/self/cgroup").read_text(encoding="utf-8").splitlines():
            if line.startswith("0::"):
                rel = line[3:].lstrip("/")
                break
    except OSError:
        return None
    cur = cgroup_root / rel if rel else cgroup_root
    lowest: int | None = None
    while True:
        cpu_max = cur / "cpu.max"
        if cpu_max.is_file():
            try:
                parts = cpu_max.read_text(encoding="utf-8").split()
                if len(parts) == 2 and parts[0] != "max":
                    quota, period = int(parts[0]), int(parts[1])
                    if quota > 0 and period > 0:
                        limit = max(1, quota // period)
                        lowest = limit if lowest is None else min(lowest, limit)
            except (OSError, ValueError):
                pass
        if cur == cgroup_root or cur.parent == cur:
            break
        cur = cur.parent
    return lowest


def detect_workers() -> int:
    override = os.environ.get("SB_SCRIPT_TEST_JOBS")
    if override:
        try:
            val = int(override)
            if val >= 1:
                return val
        except ValueError:
            pass
    try:
        cpus = len(os.sched_getaffinity(0))
    except AttributeError:
        cpus = os.cpu_count() or 4
    cg_limit = _cgroup_cpu_limit()
    if cg_limit is not None:
        cpus = min(cpus, cg_limit)
    return max(1, cpus)


def iter_cases(suite: unittest.TestSuite) -> list[unittest.TestCase]:
    cases: list[unittest.TestCase] = []
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            cases.extend(iter_cases(item))
        else:
            cases.append(item)
    return cases


def run_one(case: unittest.TestCase) -> tuple[unittest.TestCase, unittest.TestResult]:
    result = unittest.TestResult()
    case.run(result)
    return case, result


def main(argv: list[str]) -> int:
    tests_dir = Path(__file__).resolve().parent
    if str(tests_dir) not in sys.path:
        sys.path.insert(0, str(tests_dir))

    loader = unittest.TestLoader()
    discovered = loader.discover(start_dir=str(tests_dir), pattern="test_*.py")
    cases = iter_cases(discovered)

    filters = [arg for arg in argv if not arg.startswith("-")]
    if filters:
        cases = [c for c in cases if any(flt in c.id() for flt in filters)]

    if not cases:
        print("scripts/tests: no tests matched", file=sys.stderr)
        return 1

    workers = min(detect_workers(), len(cases))
    started = time.monotonic()
    lock = threading.Lock()
    failures: list[tuple[unittest.TestCase, str]] = []
    errors: list[tuple[unittest.TestCase, str]] = []
    skipped = 0
    done = 0

    with ThreadPoolExecutor(max_workers=workers) as pool:
        future_map = {pool.submit(run_one, case): case for case in cases}
        for future in as_completed(future_map):
            _case, res = future.result()
            with lock:
                done += 1
                if res.errors:
                    errors.extend(res.errors)
                    ch = "E"
                elif res.failures:
                    failures.extend(res.failures)
                    ch = "F"
                elif res.unexpectedSuccesses:
                    for ucase in res.unexpectedSuccesses:
                        failures.append((ucase, "Unexpected success"))
                    ch = "u"
                elif res.skipped:
                    skipped += len(res.skipped)
                    ch = "s"
                else:
                    ch = "."
                sys.stdout.write(ch)
                if done % 80 == 0:
                    sys.stdout.write("\n")
                sys.stdout.flush()

    if done % 80 != 0:
        sys.stdout.write("\n")

    elapsed = time.monotonic() - started
    for label, bucket in (("ERROR", errors), ("FAIL", failures)):
        for test_case, tb in bucket:
            print("=" * 70, file=sys.stderr)
            print(f"{label}: {test_case.id()}", file=sys.stderr)
            print("-" * 70, file=sys.stderr)
            print(tb, file=sys.stderr)

    status = "OK" if not failures and not errors else "FAILED"
    extra = f" (skipped={skipped})" if skipped else ""
    print(
        f"Ran {len(cases)} tests in {elapsed:.2f}s ({workers} workers){extra} — {status}",
        flush=True,
    )
    return 0 if status == "OK" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
