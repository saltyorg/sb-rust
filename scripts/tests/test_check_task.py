"""Tests for scripts/check.sh task stage: coverage, doc/release runs, mutation, startup, signals."""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess  # nosec B404 # test invokes nproc
import tempfile
import threading
import time
import unittest
from pathlib import Path

from harness import (
    SCRIPTS_DIR,
    CheckResult,
    GuardTestCase,
    check_run,
    run_name,
)

TEST_RUNS = (
    ("tests (crates), with", "llvm-cov"),
    ("tests (doc tests)", "doc"),
    ("tests (crates), release build", "release"),
    ("mutation score", "mutants"),
)
MUTANT_CAUGHT = '{"caught":1,"missed":0,"timeout":0}'


def _which(tool: str) -> str:
    found = shutil.which(tool)
    if not found:
        raise RuntimeError(f"tool not found: {tool}")
    return found


def _check_const(name: str) -> float:
    text = (SCRIPTS_DIR / "check.sh").read_text(encoding="utf-8")
    m = re.search(rf"^{re.escape(name)}=(\S+)", text, re.MULTILINE)
    if not m:
        raise AssertionError(f"{name} not found in scripts/check.sh")
    return float(m.group(1))


def _outcomes(caught: int, missed: int, timeout: int = 0) -> str:
    return json.dumps({"caught": caught, "missed": missed, "timeout": timeout})


def _step_output(output: str, heading: str) -> str:
    start = output.find(f"== {heading}")
    if start < 0:
        raise AssertionError(f"{heading} never ran:\n{output}")
    nxt = output.find("\x1b[1m== ", start)
    return output[start:] if nxt < 0 else output[start:nxt]


def _pid_alive(pid: int) -> bool:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
    except OSError:
        return False
    return not bool(re.match(r"^\d+ \(.*\) Z ", stat))


def _marked_pids(mark: str) -> list[int]:
    found: list[int] = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        pid = int(entry)
        try:
            cmdline = Path(f"/proc/{pid}/cmdline").read_text(
                encoding="utf-8", errors="replace"
            )
        except OSError:
            continue
        if mark in cmdline.split("\0") and _pid_alive(pid):
            found.append(pid)
    return found


def _leak_during_pass(age: str | None) -> tuple[CheckResult, list[int], str, str, bool]:
    with tempfile.TemporaryDirectory(prefix="leak-") as tmp:
        d = Path(tmp)
        pids = d / "pids"
        pids.write_text("", encoding="utf-8")
        started: list[int] = []
        try:
            env = {
                "LEAK_DURING": str(pids),
                "LEAK_DECOY_DIR": str(d / "decoy"),
                "LEAK_CP": _which("cp"),
                "LEAK_MKDIR": _which("mkdir"),
                "LEAK_READLINK": _which("readlink"),
                "LEAK_RM": _which("rm"),
                "LEAK_SETSID": _which("setsid"),
                "LEAK_SLEEP": _which("sleep"),
                "LEAK_WC": _which("wc"),
                "TMPDIR": tmp,
                "SB_MUTATION_ORPHAN_AGE": "" if age is None else age,
            }
            res = check_run(
                "task",
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                log_dir=d,
                env=env,
            )
            started = [
                int(ln) for ln in pids.read_text(encoding="utf-8").splitlines() if ln
            ]
            result_file = Path(f"{pids}.result")
            copies_file = Path(f"{pids}.copies")
            left = (
                result_file.read_text(encoding="utf-8") if result_file.exists() else ""
            )
            copies = (
                copies_file.read_text(encoding="utf-8") if copies_file.exists() else ""
            )
            decoy_alive = len(started) > 1 and _pid_alive(started[1])
            return res, started, left, copies, decoy_alive
        finally:
            for pid in started:
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass


class CheckTaskTest(GuardTestCase):
    def test_nextest_mutants_profile_and_clean_env(self) -> None:
        res = check_run(
            "task",
            work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
            env={
                "NEXTEST_PROFILE": "default",
                "NEXTEST_RETRIES": "3",
                "NEXTEST_TEST_THREADS": "1",
                "CARGO_MUTANTS_JOBS": "8",
                "CARGO_MUTANTS_MINIMUM_TEST_TIMEOUT": "1",
            },
        )
        self.assert_passes(res, "task")
        mutants = [
            c
            for c in res.calls
            if c.tool == "cargo"
            and c.args.startswith("mutants ")
            and c.args != "mutants --version"
        ]
        self.assertGreater(len(mutants), 0, res.output)
        for call in mutants:
            self.assertRegex(call.args, r"(^| )--test-tool=nextest( |$)")
            self.assertRegex(call.args, r"(^| )--cargo-test-arg=--profile=mutants( |$)")
            self.assertRegex(call.args, r"(^| )--timeout 300( |$)|--list")
        self.assertEqual(res.nextest_env or "", "", res.nextest_env)
        self.assert_refuses(
            check_run("task", versions={"cargo-nextest": "0.9.150"}),
            2,
            r"cargo-nextest.*0\.9\.150.*0\.9\.151",
        )
        self.assert_refuses(
            check_run("task", versions={"cargo-nextest": None}),
            2,
            r"cargo-nextest not installed",
        )

    def test_coverage_doc_and_release_runs_and_timeouts(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        res = check_run("task", work=work)
        self.assert_passes(res, "task")
        runs = [
            c.args
            for c in res.calls
            if c.tool == "cargo"
            and re.match(r"^(llvm-cov|test|nextest) ", c.args)
            and not c.args.endswith(" --version")
        ]
        self.assertEqual(len(runs), 4, res.output)
        cov_runs = [r for r in runs if r.startswith("llvm-cov ")]
        rel_runs = [r for r in runs if not r.startswith("llvm-cov ")]
        self.assertEqual(len(cov_runs), 1, res.output)
        self.assertEqual(len(rel_runs), 3, res.output)
        self.assertRegex(
            cov_runs[0],
            r"^llvm-cov nextest --locked --profile release-tests -p sb -p sb-ansible .* -p sb-foo .*--ignore-filename-regex .*--lcov --output-path target/lcov\.info$",
        )
        self.assertRegex(rel_runs[0], r"^test .*--doc -p sb-foo$")
        crates_m = re.search(r"(?: -p \S+)+", cov_runs[0])
        if crates_m is None:
            self.fail(f"missing -p flags in {cov_runs[0]!r}")
        crates = crates_m.group(0)
        self.assertRegex(crates, r" -p sb -p sb-ansible .* -p sb-foo ")
        self.assertEqual(
            rel_runs[1],
            f"test --locked --quiet --profile release-tests --no-run{crates}",
        )
        self.assertEqual(
            rel_runs[2],
            f"test --locked --quiet --profile release-tests --no-fail-fast --lib --bins --tests{crates}",
        )
        bounded = [c.args for c in res.calls if c.tool == "timeout"]
        self.assertEqual(
            bounded,
            [
                f"--kill-after=30 1800 cargo {rel_runs[0]}",
                f"--kill-after=30 1800 cargo {rel_runs[2]}",
            ],
            res.output,
        )
        self.assertFalse(
            any(
                c.tool == "cargo"
                and c.args.startswith("nextest ")
                and c.args != "nextest --version"
                for c in res.calls
            ),
            res.output,
        )

        for at, step, after in (
            ("doc", "tests (doc tests)", "diff-cover"),
            ("release", "tests (crates), release build", "mutants"),
        ):
            timed = check_run("task", work=work, env={"TIMEOUT_EXPIRES": at})
            self.assertEqual(timed.status, 124, f"{at}:\n{timed.output}")
            self.assertIn(
                f"check: {step}: still running after 1800 s, ended (a hung test?)",
                timed.output,
            )
            ran = [
                run_name(c.args) if c.tool == "cargo" else c.tool
                for c in timed.calls
                if not re.search(r"(^|\s)(--version|install --list)$", c.args)
            ]
            self.assertNotIn(
                after, ran, f"{after} ran after {at} was ended:\n{timed.output}"
            )

    def test_failing_run_propagates_status_and_stops(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        for at, after in (
            ("llvm-cov", "diff-cover"),
            ("build", "mutants"),
            ("release", "mutants"),
        ):
            res = check_run("task", work=work, env={"RUN_FAILS_AT": at})
            self.assertEqual(res.status, 101, f"{at}:\n{res.output}")
            self.assertNotRegex(res.output, r"check task: all passed")
            ran = [
                run_name(c.args) if c.tool == "cargo" else c.tool
                for c in res.calls
                if not re.search(r"(^|\s)(--version|install --list)$", c.args)
            ]
            self.assertIn(at, ran, f"{at} never ran:\n{res.output}")
            self.assertNotIn(
                after, ran, f"{after} ran after failing {at}:\n{res.output}"
            )

    def test_stop_gate_by_pid_ends_llvm_cov_release_and_mutants_children(self) -> None:
        for at in ("llvm-cov", "release", "mutants"):
            with tempfile.TemporaryDirectory(prefix="stop-") as tmp:
                d = Path(tmp)
                ready = d / "pids"
                mark = f"0.000{os.getpid():07d}{threading.get_ident()}{len(at)}"
                try:
                    res = check_run(
                        "task",
                        work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                        log_dir=d,
                        stop_when=ready,
                        env={
                            "STOP_RUN": str(ready),
                            "STOP_RUN_AT": at,
                            "STOP_SLEEP": _which("sleep"),
                            "STOP_MARK": mark,
                            "STOP_PGREP": _which("pgrep"),
                            "STOP_WC": _which("wc"),
                            "TMPDIR": tmp,
                        },
                    )
                    self.assertEqual(
                        res.status,
                        143,
                        f"check.sh did not end by signal:\n{res.output}",
                    )
                    self.assertEqual(
                        Path(f"{ready}.count").read_text(encoding="utf-8").strip(),
                        "2",
                        f"the run and its child were not running:\n{res.output}",
                    )
                    for _ in range(50):
                        if not _marked_pids(mark):
                            break
                        time.sleep(0.1)
                    self.assertEqual(
                        _marked_pids(mark),
                        [],
                        f"the {at} run or child outlived gate:\n{res.output}",
                    )
                finally:
                    for pid in _marked_pids(mark):
                        try:
                            os.kill(pid, signal.SIGKILL)
                        except OSError:
                            pass

    def test_signals_not_ignored_in_test_runs(self) -> None:
        with tempfile.TemporaryDirectory(prefix="signals-") as tmp:
            d = Path(tmp)
            probe = d / "masks"
            res = check_run(
                "task",
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                log_dir=d,
                env={"SIGNALS_PROBE": str(probe)},
            )
            self.assert_passes(res, "task")
            masks = [
                ln.split(" ")
                for ln in probe.read_text(encoding="utf-8").strip().splitlines()
            ]
            self.assertEqual(
                sorted(m[0] for m in masks),
                sorted(["llvm-cov", "doc", "build", "release"]),
                str(masks),
            )
            for sub, mask in masks:
                self.assertEqual(int(mask, 16) & 0x4006, 0, f"{sub} ignores {mask}")

    def test_skips_reporting(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        none = check_run("task", work=work, env={"MUTANTS_LISTED": MUTANT_CAUGHT})
        self.assert_passes(none, "task")
        for heading, _ in TEST_RUNS:
            self.assertRegex(_step_output(none.output, heading), r"\nskipped: none\n")

        some = check_run(
            "task",
            work=work,
            env={"STUB_SKIPS": "b,a", "MUTANTS_LISTED": MUTANT_CAUGHT},
        )
        self.assert_passes(some, "task")
        for heading, run in TEST_RUNS:
            expected = (
                f"\nskipped: 2\n"
                f"skipped: {run}::a (crates/foo/tests/t.rs): needs root\n"
                f"skipped: {run}::b (crates/foo/tests/t.rs): needs root\n"
            )
            self.assertIn(
                expected,
                _step_output(some.output, heading),
                f"{heading}:\n{some.output}",
            )

        failed = check_run(
            "task", work=work, env={"STUB_SKIPS": "a", "RUN_FAILS_AT": "llvm-cov"}
        )
        self.assertEqual(failed.status, 101, failed.output)
        self.assertIn(
            "\nskipped: 1\nskipped: llvm-cov::a (crates/foo/tests/t.rs): needs root\n",
            _step_output(failed.output, TEST_RUNS[0][0]),
        )

    def test_git_config_and_plain_diff_isolation(self) -> None:
        with tempfile.TemporaryDirectory(prefix="git-config-") as tmp:
            d = Path(tmp)
            planted = d / "planted.gitconfig"
            planted.write_text("[pull]\n\trebase = true\n", encoding="utf-8")
            probe = d / "probe"
            res = check_run(
                "task",
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                log_dir=d,
                env={
                    "MUTANTS_LISTED": MUTANT_CAUGHT,
                    "GIT_CONFIG_PROBE": str(probe),
                    "GIT_CONFIG_GLOBAL": str(planted),
                    "GIT_CONFIG_SYSTEM": str(planted),
                    "XDG_CONFIG_HOME": tmp,
                    "GIT_CONFIG": str(planted),
                    "GIT_CONFIG_COUNT": "1",
                    "GIT_CONFIG_KEY_0": "pull.rebase",
                    "GIT_CONFIG_VALUE_0": "true",
                    "GIT_CONFIG_PARAMETERS": "'pull.rebase'='true'",
                },
            )
            self.assert_passes(res, "task")
            expected_lines = sorted(
                f"{run} empty empty none unset unset unset"
                for run in ("llvm-cov", "doc", "build", "release", "mutants")
            )
            self.assertEqual(
                sorted(probe.read_text(encoding="utf-8").splitlines()),
                expected_lines,
                res.output,
            )

        res_diff = check_run(
            "task",
            files={
                "external-diff.sh": "#!/bin/sh\necho EXTERNAL\n",
                "README.md": "base\n",
                ".gitattributes": "*.md diff=hide\n*.rs diff=hide\n",
                "crates/foo/src/old.rs": "pub fn old() {}\n",
            },
            work={
                "README.md": "changed SECRET\n",
                "crates/foo/src/old.rs": "pub fn old() -> u8 { 1 }\n",
                "crates/foo/src/lib.rs": "pub fn f() {}\n",
            },
            config={
                "diff.noprefix": "true",
                "diff.mnemonicPrefix": "true",
                "color.ui": "always",
                "color.diff": "always",
                "diff.external": "./external-diff.sh",
                "diff.hide.textconv": "sed s/SECRET/xxxx/; s/pub/xxx/",
            },
        )
        self.assert_passes(res_diff, "task")
        if res_diff.gitleaks_input is None or res_diff.changes_diff is None:
            self.fail(f"missing gitleaks_input or changes_diff:\n{res_diff.output}")
        self.assertIn("+++ b/README.md", res_diff.gitleaks_input)
        self.assertIn("+changed SECRET", res_diff.gitleaks_input)
        self.assertIn("+pub fn f() {}", res_diff.changes_diff)
        self.assertIn("+++ b/crates/foo/src/old.rs", res_diff.changes_diff)
        self.assertIn("+pub fn old() -> u8 { 1 }", res_diff.changes_diff)
        self.assertIn("+++ b/crates/foo/src/lib.rs", res_diff.changes_diff)
        for text in (res_diff.gitleaks_input, res_diff.changes_diff):
            self.assertNotIn("EXTERNAL", text)
            self.assertNotIn("\x1b[", text)

    def test_mutation_scoring_and_error_handling(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}

        def two(wide: str, journal: str) -> CheckResult:
            return check_run(
                "task",
                work=work,
                env={"MUTANTS_LISTED": wide, "MUTANTS_LISTED_JOURNAL": journal},
            )

        min_score = int(_check_const("MUTATION_MIN"))
        at10 = min_score * 10
        half = at10 // 2
        fewer = two(
            _outcomes(half, 500 - half),
            _outcomes(at10 - half - 1, 500 - (at10 - half - 1)),
        )
        self.assert_refuses(
            fewer,
            1,
            rf"caught {at10 - 1} of 1000 viable mutants: {(at10 - 1) / 10:.1f}%",
        )
        at = two(
            _outcomes(half, 500 - half), _outcomes(at10 - half, 500 - (at10 - half))
        )
        self.assert_passes(at, "task")
        self.assertRegex(
            at.output, rf"caught {at10} of 1000 viable mutants: {min_score:.1f}%"
        )
        self.assert_refuses(
            two(_outcomes(2, 0), _outcomes(0, 1)),
            1,
            r"caught 2 of 3 viable mutants: 66\.7%",
        )
        none = two(_outcomes(0, 0), _outcomes(0, 0))
        self.assert_passes(none, "task")
        self.assertRegex(none.output, r"caught 0 of 0 viable mutants: 100\.0%")
        self.assert_refuses(
            two(_outcomes(8, 1), _outcomes(0, 0, 2)),
            1,
            r"caught 8 of 11 viable mutants: 72\.7%",
        )

        def one(extra: dict[str, str]) -> CheckResult:
            return check_run(
                "task", work=work, env={"MUTANTS_LISTED": _outcomes(1, 0), **extra}
            )

        self.assert_refuses(
            one({"MUTANTS_LISTED": '{"caught":1}'}),
            2,
            r"has no caught, missed and timeout counts",
        )
        self.assert_refuses(
            one({"MUTANTS_LISTED": "null"}),
            2,
            r"has no caught, missed and timeout counts",
        )
        self.assert_passes(one({"MUTANTS_EXIT": "2"}), "task")
        self.assert_passes(one({"MUTANTS_EXIT": "3"}), "task")
        self.assert_refuses(one({"MUTANTS_EXIT": "4"}), 2, r"cargo-mutants exited 4")
        self.assert_refuses(
            one({"MUTANTS_EXIT": "125"}), 2, r"the mutation sandbox could not be set up"
        )
        self.assert_refuses(
            one({"MUTANTS_NO_OUTCOMES": "1"}), 2, r"cargo-mutants wrote no outcomes"
        )

    def test_mutation_jobs_and_cgroup_thread_sharing(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        with tempfile.TemporaryDirectory(prefix="cg-") as tmp:
            d = Path(tmp)
            root, mid, leaf = (
                d / "root",
                d / "root" / "mid",
                d / "root" / "mid" / "leaf",
            )
            leaf.mkdir(parents=True)
            for cg in (root, mid, leaf):
                (cg / "cgroup.controllers").write_text("cpu memory\n", encoding="utf-8")
            (d / "cpu.max").write_text("100000 100000\n", encoding="utf-8")
            (root / "cpu.max").write_text("max 100000\n", encoding="utf-8")

            def quota(mid_cpus: int | None, leaf_cpus: int | None) -> None:
                (mid / "cpu.max").write_text(
                    ("max" if mid_cpus is None else str(mid_cpus * 100000))
                    + " 100000\n",
                    encoding="utf-8",
                )
                (leaf / "cpu.max").write_text(
                    ("max" if leaf_cpus is None else str(leaf_cpus * 100000))
                    + " 100000\n",
                    encoding="utf-8",
                )

            def run_mut(extra: dict[str, str]) -> CheckResult:
                return check_run(
                    "task",
                    work=work,
                    env={
                        "MUTANTS_LISTED": _outcomes(1, 0),
                        "SB_CHECK_CGROUP": str(leaf),
                        **extra,
                    },
                )

            def shape(res: CheckResult) -> list[str]:
                out: list[str] = []
                for call in res.calls:
                    if (
                        call.tool == "cargo"
                        and call.args.startswith("mutants ")
                        and call.args != "mutants --version"
                        and not re.search(r" --list( |$)", call.args)
                    ):
                        parts = []
                        for pat in (
                            r" --jobs (\S+)",
                            r" --cargo-test-arg=--test-threads=(\S+)",
                            r" --jobserver-tasks=(\S+)",
                        ):
                            m = re.search(pat, call.args)
                            parts.append(m.group(1) if m else "none")
                        out.append(" ".join(parts))
                return out

            quota(None, None)
            by_default = run_mut({"CARGO_MUTANTS_JOBS": "9", "STUB_NPROC": "48"})
            self.assert_passes(by_default, "task")
            self.assertEqual(shape(by_default), ["8 6 6"], by_default.output)

            quota(24, 36)
            self.assertEqual(shape(run_mut({"STUB_NPROC": "48"})), ["4 6 6"])
            quota(36, 12)
            self.assertEqual(shape(run_mut({"STUB_NPROC": "48"})), ["3 4 4"])

            quota(None, None)
            five = run_mut({"SB_MUTATION_JOBS": "5", "STUB_NPROC": "48"})
            self.assert_passes(five, "task")
            self.assertEqual(shape(five), ["5 9 9"], five.output)

            quota(11, None)
            eleven = run_mut({"STUB_NPROC": "48"})
            self.assertEqual(shape(eleven), ["2 5 5"], eleven.output)
            self.assertRegex(
                eleven.output,
                r"mutants: 2 job\(s\) at once, not 3: each keeps 4 of the 11 CPUs' test threads at least",
            )

            quota(None, None)
            self.assertEqual(shape(run_mut({"STUB_NPROC": "7"})), ["1 7 7"])
            self.assertEqual(shape(run_mut({"STUB_NPROC": "2"})), ["1 2 2"])
            self.assertEqual(
                shape(run_mut({"STUB_NPROC": "7", "SB_MUTATION_JOBS": "1"})), ["1 7 7"]
            )

            nproc_proc = subprocess.run(  # nosec B603 B607 # reads host nproc without OpenMP overrides
                ["bash", "-c", "env -u OMP_NUM_THREADS -u OMP_THREAD_LIMIT nproc"],
                capture_output=True,
                text=True,
                check=True,
            )
            real_nproc = nproc_proc.stdout.strip()
            omp = run_mut(
                {
                    "OMP_NUM_THREADS": "1",
                    "OMP_THREAD_LIMIT": "1",
                    "SB_MUTATION_JOBS": "1",
                    "STUB_NPROC": "host",
                }
            )
            self.assertEqual(shape(omp), [f"1 {real_nproc} {real_nproc}"], omp.output)

        for bad in ("0", "08", "x", "-1", "2 3"):
            self.assert_refuses(
                check_run("fast", env={"SB_MUTATION_JOBS": bad}),
                2,
                r"SB_MUTATION_JOBS must be a whole number of jobs",
            )

    def test_startup_benchmark_and_mutation_gating_and_empty_diff(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        max_ms = _check_const("STARTUP_MAX_MS")
        at = check_run("task", work=work, env={"HYPERFINE_MEDIAN": str(max_ms / 1000)})
        self.assert_passes(at, "task")
        self.assertRegex(
            at.output, rf"target/release/sb version: median {max_ms:.2f} ms"
        )
        self.assert_refuses(
            check_run(
                "task", work=work, env={"HYPERFINE_MEDIAN": str((max_ms + 0.01) / 1000)}
            ),
            1,
            rf"sb version: median {max_ms + 0.01:.2f} ms",
        )
        self.assert_refuses(
            check_run(
                "task",
                work=work,
                env={"HYPERFINE_MEDIAN_HELP": str((max_ms + 0.01) / 1000)},
            ),
            1,
            rf"sb --help: median {max_ms + 0.01:.2f} ms",
        )
        self.assert_refuses(
            check_run("task", work=work, env={"HYPERFINE_NO_MEDIAN": "1"}),
            2,
            r"no wall-clock median in the hyperfine output",
        )

        def mutant_calls(res: CheckResult) -> int:
            return sum(
                1
                for c in res.calls
                if c.tool == "cargo"
                and c.args.startswith("mutants ")
                and "--version" not in c.args
            )

        off = check_run(
            "task",
            work=work,
            env={
                "SB_GATE_MUTATION": "off",
                "GITHUB_ACTIONS": "true",
                "MUTANTS_LISTED": MUTANT_CAUGHT,
            },
        )
        self.assert_passes(off, "task")
        self.assertEqual(mutant_calls(off), 0, off.output)
        self.assertRegex(
            _step_output(off.output, "mutation score"),
            r"\nskipped: SB_GATE_MUTATION=off: the mutation passes are the local gate's\n",
        )
        self.assertTrue(
            any(
                c.tool == "diff-cover" and "--compare-branch=HEAD" in c.args
                for c in off.calls
            ),
            off.output,
        )
        self.assertTrue(
            any(
                c.tool == "cargo" and c.args.startswith("llvm-cov ") for c in off.calls
            ),
            off.output,
        )

        for val in (None, "on"):
            extra = {"MUTANTS_LISTED": MUTANT_CAUGHT}
            if val is not None:
                extra["SB_GATE_MUTATION"] = val
            res = check_run("task", work=work, env=extra)
            self.assert_passes(res, "task")
            self.assertGreater(mutant_calls(res), 0, f"{val}:\n{res.output}")

        bad = check_run("task", work=work, env={"SB_GATE_MUTATION": "no"})
        self.assert_refuses(
            bad, 2, r"check: SB_GATE_MUTATION must be on or off, got 'no'"
        )
        self.assertNotRegex(bad.output, r"== ")

        local = check_run(
            "task",
            work=work,
            env={"SB_GATE_MUTATION": "off", "MUTANTS_LISTED": MUTANT_CAUGHT},
        )
        self.assert_refuses(
            local,
            2,
            r"check: SB_GATE_MUTATION=off is CI's \(GitHub Actions\); the local gate runs the mutation passes",
        )
        self.assertNotRegex(local.output, r"== ")

        empty = check_run("task")
        self.assert_passes(empty, "task")
        for heading in ("changed-line coverage", "mutation score"):
            self.assertRegex(
                _step_output(empty.output, heading),
                r"\nskipped: no changed lines since HEAD\n",
            )
        self.assertFalse(
            any(
                c.tool == "diff-cover" and "--version" not in c.args
                for c in empty.calls
            ),
            empty.output,
        )
        one = check_run("task", work=work, env={"MUTANTS_LISTED": MUTANT_CAUGHT})
        self.assert_passes(one, "task")
        self.assertTrue(
            any(
                c.tool == "diff-cover" and "--compare-branch=HEAD" in c.args
                for c in one.calls
            ),
            one.output,
        )
        self.assertTrue(
            any(
                c.tool == "cargo"
                and c.args.startswith("mutants ")
                and "--list" not in c.args
                for c in one.calls
            ),
            one.output,
        )
        self.assertNotRegex(one.output, r"no changed lines since")

    def test_stale_insta_pending_snapshots_fail_before_tests(self) -> None:
        ignore = {".gitignore": "/target/\n*.pending-snap\n*.snap.new\n"}
        stale = {
            "crates/foo/src/lib.rs": "pub fn f() {}\n",
            "crates/foo/src/.lib.rs.pending-snap": "{}\n",
            "crates/foo/src/snapshots/foo__a.snap.new": "---\n",
        }
        res = check_run("task", files=ignore, work=stale)
        self.assert_refuses(res, 1, r"crates/foo/src/\.lib\.rs\.pending-snap")
        self.assertRegex(res.output, r"crates/foo/src/snapshots/foo__a\.snap\.new")
        self.assertRegex(res.output, r"read-only")
        self.assertRegex(
            res.output,
            r"find crates -type f \\\( -name '\*\.pending-snap' -o -name '\*\.snap\.new' \\\) -delete",
        )
        self.assertFalse(
            any(
                c.tool == "cargo"
                and re.match(r"^(llvm-cov|test|nextest) ", c.args)
                and not c.args.endswith(" --version")
                for c in res.calls
            ),
            res.output,
        )
        self.assert_passes(
            check_run(
                "task", files=ignore, work={"crates/foo/src/lib.rs": "pub fn f() {}\n"}
            ),
            "task",
        )
        self.assert_passes(check_run("fast", files=ignore, work=stale), "fast")

    def test_mutation_pass_leaks_and_orphan_sweeper(self) -> None:
        with tempfile.TemporaryDirectory(prefix="leak-") as tmp:
            d = Path(tmp)
            pids = d / "pids"
            pids.write_text("", encoding="utf-8")
            started: list[int] = []
            try:
                res = check_run(
                    "task",
                    work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                    log_dir=d,
                    env={
                        "LEAK_PIDS": str(pids),
                        "LEAK_DECOY_DIR": str(d / "decoy"),
                        "LEAK_CP": _which("cp"),
                        "LEAK_MKDIR": _which("mkdir"),
                        "LEAK_RM": _which("rm"),
                        "LEAK_SETSID": _which("setsid"),
                        "LEAK_SLEEP": _which("sleep"),
                        "LEAK_WC": _which("wc"),
                        "TMPDIR": tmp,
                    },
                )
                started = [
                    int(ln)
                    for ln in pids.read_text(encoding="utf-8").splitlines()
                    if ln
                ]
                self.assert_passes(res, "task")
                self.assertEqual(len(started), 3, res.output)
                self.assertEqual(
                    Path(f"{pids}.copies").read_text(encoding="utf-8"),
                    "runs\nruns\n",
                    res.output,
                )
                pass_tmp = Path(f"{pids}.tmpdir").read_text(encoding="utf-8").strip()
                self.assertRegex(pass_tmp, rf"^{re.escape(tmp)}/sb-mutants-0\.\w+$")
                self.assertFalse(
                    Path(pass_tmp).exists(), f"pass directory left: {pass_tmp}"
                )
                for _ in range(50):
                    if not _pid_alive(started[0]) and not _pid_alive(started[2]):
                        break
                    time.sleep(0.1)
                self.assertFalse(
                    _pid_alive(started[0]),
                    f"leaked process {started[0]} still running:\n{res.output}",
                )
                self.assertFalse(
                    _pid_alive(started[2]),
                    f"leaked shell {started[2]} still running:\n{res.output}",
                )
                self.assertTrue(
                    _pid_alive(started[1]),
                    f"decoy outside pass was killed:\n{res.output}",
                )
                self.assertRegex(res.output, r"mutants: killed 2 process")
            finally:
                for pid in started:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass

        res, started, left, copies, decoy_alive = _leak_during_pass("0")
        self.assert_passes(res, "task")
        self.assertEqual(len(started), 3, res.output)
        self.assertEqual(copies, "runs\nruns\n", res.output)
        self.assertNotRegex(left, r"orphan")
        self.assertNotRegex(left, r"shell")
        self.assertRegex(left, r"(?m)^live$")
        self.assertTrue(decoy_alive, f"decoy outside pass was killed:\n{res.output}")
        killed = sum(
            int(m.group(1))
            for m in re.finditer(
                r"mutants: killed (\d+) orphaned process\(es\) during the pass",
                res.output,
            )
        )
        self.assertEqual(killed, 2, res.output)

        res_y, started_y, left_y, copies_y, _ = _leak_during_pass(None)
        self.assert_passes(res_y, "task")
        self.assertEqual(len(started_y), 3, res_y.output)
        self.assertEqual(copies_y, "runs\nruns\n", res_y.output)
        self.assertRegex(left_y, r"(?m)^orphan$")
        self.assertRegex(left_y, r"(?m)^shell$")
        self.assertNotRegex(res_y.output, r"during the pass")

        for bad_age in ("2m", "08", "-1"):
            self.assert_refuses(
                check_run("fast", env={"SB_MUTATION_ORPHAN_AGE": bad_age}),
                2,
                r"SB_MUTATION_ORPHAN_AGE must be a whole number",
            )


if __name__ == "__main__":
    unittest.main()
