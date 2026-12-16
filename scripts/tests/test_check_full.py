"""Tests for scripts/check.sh full stage: cross builds, containers, ratchets, hangup, rehearsals."""

from __future__ import annotations

import hashlib
import math
import os
import re
import shutil
import signal
import tempfile
import threading
import time
import unittest
from pathlib import Path

from harness import (
    REPO_ROOT,
    SCRIPTS_DIR,
    TOOLS_MD,
    CheckResult,
    GuardTestCase,
    check_run,
)

CRATE_WORK = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
RELEASE_YML = (
    "on: push\n"
    "jobs:\n"
    "  gate:\n"
    "    runs-on: ubuntu-26.04\n"
    "    steps:\n"
    "      - run: gate\n"
    "  containers:\n"
    "    runs-on: ubuntu-24.04\n"
    "    steps:\n"
    "      - run: suites\n"
    "  build:\n"
    "    runs-on: ubuntu-22.04\n"
    "    steps:\n"
    "      - run: build\n"
)
BOTH_FILES = {".github/workflows/release.yml": RELEASE_YML}
BOTH_WORK = {"crates/journal/tests/suite.sh": "#!/bin/sh\n"}


def _manifest(name: str) -> str:
    return f'[package]\nname = "{name}"\n\n[lints]\nworkspace = true\n'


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


def _rehearsals(res: CheckResult) -> list[str]:
    return [c.args for c in res.calls if c.tool == "ci-rehearsal"]


def _container_runs(res: CheckResult) -> list[str]:
    return [a for a in _rehearsals(res) if a.startswith("--containers")]


def _hangup_runs(res: CheckResult) -> int:
    return sum(1 for c in res.calls if c.tool == "hangup-systemd")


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


class CheckFullTest(GuardTestCase):
    def test_cargo_locked_target_dirs_and_cross_caps(self) -> None:
        res = check_run(
            "full",
            work=CRATE_WORK,
            env={
                "CARGO_TARGET_DIR": "/nonexistent/elsewhere",
                "CARGO_BUILD_TARGET_DIR": "/nonexistent/elsewhere",
                "CARGO_LLVM_COV_TARGET_DIR": "/nonexistent/elsewhere",
            },
        )
        self.assert_passes(res, "full")
        cargo = [
            c
            for c in res.calls
            if c.tool == "cargo"
            and c.args != "install --list"
            and not c.args.endswith(" --version")
        ]
        for sub in (
            "fmt",
            "clippy",
            "test",
            "llvm-cov",
            "nextest",
            "mutants",
            "build",
            "deny",
        ):
            self.assertTrue(
                any(c.args.split(" ", 1)[0] == sub for c in cargo),
                f"no cargo {sub}:\n{res.output}",
            )
        for call in cargo:
            expected_target = (
                "unset"
                if call.args.startswith("mutants")
                else str(Path(res.root) / "target")
            )
            self.assertEqual(call.target, expected_target, f"cargo {call.args}")
            self.assertEqual(call.build_target, "unset", f"cargo {call.args}")
            self.assertEqual(call.cov_target, "unset", f"cargo {call.args}")
            if not call.args.startswith("fmt"):
                self.assertRegex(
                    call.args, r"(^| )(--locked|--cargo-arg=--locked)( |$)"
                )

        cross_calls = [
            c for c in res.calls if c.tool == "cross" and c.args != "--version"
        ]
        self.assertEqual(len(cross_calls), 2, res.output)
        by_arch = {
            (
                "aarch64"
                if "--target aarch64-unknown-linux-gnu" in c.args
                else "x86_64"
            ): c
            for c in cross_calls
        }
        self.assertEqual(set(by_arch), {"x86_64", "aarch64"}, res.output)
        for arch, sub in (("x86_64", "cross-gnu"), ("aarch64", "cross-gnu-arm64")):
            call = by_arch[arch]
            self.assertEqual(call.target, str(Path(res.root) / "target" / sub))
            self.assertRegex(call.args, r"(^| )--locked( |$)")
            self.assertRegex(call.args, rf"(^| )--target {arch}-unknown-linux-gnu( |$)")

        self.assertEqual(res.cross_opts, "--memory 16g --cpus 8\n" * 2, res.output)
        small = check_run("full", env={"STUB_NPROC": "4"})
        self.assert_passes(small, "full")
        self.assertEqual(small.cross_opts, "--memory 16g --cpus 4\n" * 2, small.output)
        eight = check_run("full", env={"STUB_NPROC": "8"})
        self.assert_passes(eight, "full")
        self.assertEqual(eight.cross_opts, "--memory 16g --cpus 8\n" * 2, eight.output)

    def test_release_binary_seam_free_tests(self) -> None:
        res = check_run("full", work=CRATE_WORK)
        self.assert_passes(res, "full")
        self.assertRegex(res.binary_runs or "", r"^nextest /.*/target/release/sb\n$")
        self.assertTrue(
            any(
                c.tool == "cargo"
                and re.match(
                    r"^nextest run --locked --cargo-profile release-tests --profile release-tests -p .* -E binary_id\(sb::release_e2e\)$",
                    c.args,
                )
                for c in res.calls
            ),
            res.output,
        )
        failed = check_run("full", work=CRATE_WORK, env={"BINARY_RUN_FAILS": "1"})
        self.assertEqual(failed.status, 101, failed.output)
        self.assertNotRegex(failed.output, r"check full: all passed")
        self.assertIsNone(check_run("task", work=CRATE_WORK).binary_runs)

    def test_ubuntu_containers_and_qemu_checks(self) -> None:
        res = check_run("full", work=CRATE_WORK)
        self.assert_passes(res, "full")
        runs = [
            c
            for c in res.calls
            if c.tool == "docker" and c.args.startswith("run ") and " ubuntu:" in c.args
        ]
        releases = sorted(
            m.group(1)
            for c in runs
            if (m := re.search(r" ubuntu:(\S+) ", c.args)) is not None
        )
        self.assertEqual(releases, ["22.04", "24.04", "26.04"], res.output)
        x86_bin = str(
            Path(res.root) / "target/cross-gnu/x86_64-unknown-linux-gnu/production/sb"
        )
        for call in runs:
            self.assertIn(f" -v {x86_bin}:/sb:ro ", call.args)
            self.assertRegex(call.args, r"(^| )--rm( |$)")
            self.assertRegex(call.args, r"(^| )--network none( |$)")
            self.assertRegex(call.args, r"(^| )-e SB_LOG_DIR=\S+( |$)")
            self.assertRegex(call.args, r" /sb version$")
        self.assertRegex(res.output, r"ubuntu:26\.04: Saltbox CLI version")

        builds = [c.args for c in res.calls if c.tool == "cross"]
        self.assertTrue(
            any(
                re.search(
                    r" --profile production .*--target aarch64-unknown-linux-gnu", a
                )
                for a in builds
            )
        )
        self.assertTrue(
            any(re.search(r"--target x86_64-unknown-linux-gnu", a) for a in builds)
        )
        qemu = [
            c
            for c in res.calls
            if c.tool == "docker" and "qemu-aarch64-static" in c.args
        ]
        self.assertEqual(len(qemu), 1, res.output)
        arm_bin = str(
            Path(res.root)
            / "target/cross-gnu-arm64/aarch64-unknown-linux-gnu/production/sb"
        )
        self.assertIn(f" -v {arm_bin}:/sb:ro ", qemu[0].args)
        self.assertRegex(qemu[0].args, r"(^| )--network none( |$)")
        dockerfile = (REPO_ROOT / "build" / "qemu.Dockerfile").read_bytes()
        image = f"sb-rust-gate/qemu-check:{hashlib.sha256(dockerfile).hexdigest()[:12]}"
        self.assertIn(
            f" {image} qemu-aarch64-static -L /usr/aarch64-linux-gnu /sb version",
            qemu[0].args,
        )
        image_builds = [
            c.args
            for c in res.calls
            if c.tool == "docker" and c.args.startswith("build ")
        ]
        self.assertEqual(
            image_builds,
            [f"build --quiet --tag {image} --file build/qemu.Dockerfile build"],
            res.output,
        )
        self.assertRegex(res.output, r"aarch64 \(QEMU\): Saltbox CLI version")

        cached = check_run("full", work=CRATE_WORK, env={"QEMU_IMAGE_PRESENT": "1"})
        self.assert_passes(cached, "full")
        self.assertEqual(
            [
                c
                for c in cached.calls
                if c.tool == "docker" and c.args.startswith("build ")
            ],
            [],
        )

        self.assert_refuses(
            check_run("full", env={"QEMU_FAILS": "1"}),
            1,
            r"aarch64 production binary doesn.t run under QEMU",
        )
        for release in ("22.04", "26.04"):
            self.assert_refuses(
                check_run("full", env={"DOCKER_FAILS": release}),
                1,
                rf"ubuntu:{re.escape(release)}.*can.t run",
            )
        self.assert_refuses(
            check_run("full", env={"DOCKER_DOWN": "1"}),
            2,
            r"docker could not run a ubuntu:22\.04 container",
        )

    def test_project_coverage_size_ratchet_and_pq(self) -> None:
        res = check_run("full", work=CRATE_WORK)
        self.assert_passes(res, "full")
        self.assertRegex(
            res.output,
            r"(?m)^lines: 99\.000% \(990 of 1000\), floor [\d.]+%, failing below [\d.]+%$",
        )
        self.assertRegex(
            res.output,
            r"(?m)^functions: 99\.000% \(99 of 100\), floor [\d.]+%, failing below [\d.]+%$",
        )

        tol = _check_const("PROJECT_COVERAGE_TOLERANCE_MAX")
        for lf, lh, fnf, fnh in (
            ("COV_LF", "COV_LH", "COV_FNF", "COV_FNH"),
            ("COV_FNF", "COV_FNH", "COV_LF", "COV_LH"),
        ):
            floor = _check_const(
                "PROJECT_LINES_MIN" if lf == "COV_LF" else "PROJECT_FUNCTIONS_MIN"
            )
            hits = round((floor - tol) * 100)
            at_env = {lf: "10000", lh: str(hits), fnf: "100", fnh: "100"}
            self.assert_passes(check_run("full", work=CRATE_WORK, env=at_env), "full")
            below_env = {**at_env, lh: str(hits - 1)}
            name, other = (
                ("lines", "functions") if lf == "COV_LF" else ("functions", "lines")
            )
            failed = check_run("full", work=CRATE_WORK, env=below_env)
            self.assert_refuses(failed, 1, rf"(?m)^{name}: .*: below$")
            self.assertRegex(failed.output, rf"(?m)^{other}: .*%$")
            self.assert_passes(
                check_run("task", work=CRATE_WORK, env=below_env), "task"
            )

        self.assert_refuses(
            check_run("full", work=CRATE_WORK, env={"COV_NONE": "1"}),
            2,
            r"nothing under crates/",
        )

        today = int(_check_const("SIZE_RATCHET_MAX_BYTES"))
        pct = _check_const("SIZE_TOLERANCE_MAX_PCT")
        ceiling = today + math.floor(today * pct / 100)
        at_size = check_run("full", work=CRATE_WORK, env={"SIZE_BYTES": str(ceiling)})
        self.assert_passes(at_size, "full")
        self.assertRegex(at_size.output, rf"sb: {ceiling} bytes")
        self.assertRegex(at_size.output, rf"at most {ceiling} bytes")
        self.assert_refuses(
            check_run("full", work=CRATE_WORK, env={"SIZE_BYTES": str(ceiling + 1)}),
            1,
            r"above the ratchet",
        )

        self.assert_refuses(
            check_run("full", work=CRATE_WORK, env={"NO_PQ": "1"}),
            1,
            r"lacks rustls's prefer-post-quantum",
        )

    def test_aarch64_skips_production_and_rehearsal(self) -> None:
        res = check_run(
            "full", arch="aarch64", versions={"cross": None, "docker": None}
        )
        self.assert_passes(res, "full")
        self.assertRegex(res.output, r"skipped: .*aarch64")
        self.assertEqual(
            [c for c in res.calls if c.tool in {"cross", "docker"}], [], res.output
        )
        self.assertEqual(_rehearsals(res), [], res.output)
        self.assertRegex(
            res.output,
            r"skipped: the rehearsal runs on an x86_64 host, and this host is aarch64",
        )

    def test_ci_rehearsal_triggers_config_and_manifests(self) -> None:
        for path in (
            "crates/foo/tests/t.rs",
            ".github/workflows/ci.yml",
            "scripts/x.sh",
            ".config/nextest.toml",
            "rust-toolchain.toml",
            "CONSTRAINTS.md",
            "Cargo.lock",
            "Cargo.toml",
            "crates/foo/Cargo.toml",
            "crates/foo/build.rs",
        ):
            base_text = {
                "CONSTRAINTS.md": TOOLS_MD,
                "crates/foo/Cargo.toml": _manifest("sb-foo"),
            }.get(path, "")
            res = check_run("full", work={path: base_text + "# changed\n"})
            self.assert_passes(res, "full")
            self.assertEqual(
                _rehearsals(res), ["--arch amd64 --base HEAD"], f"{path}:\n{res.output}"
            )

    def test_ci_rehearsal_triggers_unit_and_testing_files(self) -> None:
        for path in (
            "crates/foo/src/tests.rs",
            "crates/foo/src/a/b/tests.rs",
            "crates/foo/src/a/tests/c.rs",
            "crates/foo/src/tests/c.rs",
            "crates/foo/src/testing.rs",
            "crates/foo/src/testing/d.rs",
            "crates/foo/src/a/testing.rs",
            "crates/foo/src/testing_x.rs",
            "crates/foo/src/a/b/testing/x.rs",
        ):
            res = check_run("full", work={path: "# changed\n"})
            self.assert_passes(res, "full")
            self.assertEqual(
                _rehearsals(res), ["--arch amd64 --base HEAD"], f"{path}:\n{res.output}"
            )

    def test_ci_rehearsal_skips_for_non_runner_changes(self) -> None:
        for path in (
            "crates/foo/src/lib.rs",
            "crates/foo/src/contests.rs",
            "crates/foo/src/a/attesting.rs",
            "crates/foo/src/build.rs",
            "crates/foo/src/a/Cargo.toml",
        ):
            res = check_run("full", work={path: "pub fn f() {}\n"})
            self.assert_passes(res, "full")
            self.assertEqual(_rehearsals(res), [], f"{path}:\n{res.output}")
            self.assertRegex(
                res.output,
                r"skipped: nothing a runner shows differently changed since HEAD",
            )

    def test_ci_rehearsal_clean_base_ci_and_failures(self) -> None:
        clean = check_run("full")
        self.assert_passes(clean, "full")
        self.assertEqual(_rehearsals(clean), ["--arch amd64 --base HEAD"], clean.output)

        since = check_run(
            "full",
            commits=["chore: one\n\nReview: none, a test fixture"],
            base="HEAD~1",
        )
        self.assert_passes(since, "full")
        self.assertEqual(
            _rehearsals(since), ["--arch amd64 --base HEAD~1"], since.output
        )

        docs = check_run("full", work={"docs/x.md": "# changed\n"})
        self.assert_passes(docs, "full")
        self.assertEqual(_rehearsals(docs), [], docs.output)

        task = check_run("task", work={"crates/foo/tests/t.rs": "// changed\n"})
        self.assert_passes(task, "task")
        self.assertEqual(_rehearsals(task), [], task.output)

        ci = check_run("full", env={"GITHUB_ACTIONS": "true"})
        self.assert_passes(ci, "full")
        self.assertEqual(_rehearsals(ci), [], ci.output)
        self.assertRegex(
            ci.output, r"skipped: in GitHub Actions, where ci\.yml runs itself"
        )

        self.assert_refuses(
            check_run("full", env={"REHEARSAL_STATUS": "1"}), 1, r"CI rehearsal"
        )
        self.assert_refuses(
            check_run("full", env={"REHEARSAL_STATUS": "2"}), 2, r"CI rehearsal"
        )

    def test_containers_rehearsal_triggers(self) -> None:
        for path, text in (
            ("crates/journal/tests/suite.sh", "#!/bin/sh\n"),
            ("crates/completion/tests/shells.sh", "#!/bin/sh\n"),
            ("install/install.sh", "#!/bin/sh\n"),
            ("install/tests/x.sh", "#!/bin/sh\n"),
            ("install/tests/fixtures/a.txt", "a\n"),
            (
                ".github/workflows/release.yml",
                RELEASE_YML.replace("run: suites", "run: suites2"),
            ),
        ):
            res = check_run("full", files=BOTH_FILES, work={path: text})
            self.assert_passes(res, "full")
            self.assertEqual(
                _container_runs(res), ["--containers"], f"{path}:\n{res.output}"
            )

    def test_containers_rehearsal_skips_and_failures(self) -> None:
        for path, text in (
            (
                ".github/workflows/release.yml",
                RELEASE_YML.replace("run: build", "run: build2"),
            ),
            ("crates/foo/tests/suite.sh", "#!/bin/sh\n"),
            ("crates/foo/tests/t.rs", "// changed\n"),
            ("scripts/x.sh", "#!/bin/sh\n"),
        ):
            res = check_run("full", files=BOTH_FILES, work={path: text})
            self.assert_passes(res, "full")
            self.assertEqual(_container_runs(res), [], f"{path}:\n{res.output}")
            self.assertRegex(
                res.output,
                r"skipped: no container suite \(crates/completion/tests/shells\*\.sh, crates/journal/tests/\*\.sh, install/tests/, install/install\.sh\) or release\.yml's containers job changed since HEAD",
            )

        self.assertEqual(_container_runs(check_run("full", files=BOTH_FILES)), [])
        ci = check_run(
            "full",
            files=BOTH_FILES,
            work={"install/tests/x.sh": "#!/bin/sh\n"},
            env={"GITHUB_ACTIONS": "true"},
        )
        self.assert_passes(ci, "full")
        self.assertEqual(_container_runs(ci), [], ci.output)
        self.assertRegex(
            ci.output, r"skipped: in GitHub Actions, where release\.yml runs itself"
        )

        install_only = {"install/tests/x.sh": "#!/bin/sh\n"}
        self.assert_refuses(
            check_run(
                "full",
                files=BOTH_FILES,
                work=install_only,
                env={"REHEARSAL_STATUS": "1"},
            ),
            1,
            r"containers job",
        )
        self.assert_refuses(
            check_run(
                "full",
                files=BOTH_FILES,
                work=install_only,
                env={"REHEARSAL_STATUS": "2"},
            ),
            2,
            r"containers job",
        )

    def test_containers_rehearsal_parallel_and_sequential_coordination(self) -> None:
        install_only = {"install/tests/x.sh": "#!/bin/sh\n"}
        with tempfile.TemporaryDirectory(prefix="meet-") as tmp:
            res = check_run(
                "full", files=BOTH_FILES, work=BOTH_WORK, env={"REHEARSAL_MEET": tmp}
            )
            self.assert_passes(res, "full")
            self.assertEqual(
                sorted(_rehearsals(res)),
                ["--arch amd64 --base HEAD", "--containers"],
                res.output,
            )
            markers = [
                "== CI rehearsal: ci.yml's task job",
                "rehearsal stub: task met containers",
                "== CI rehearsal: release.yml's containers job",
                "rehearsal stub: containers met task",
                "check full: all passed",
            ]
            positions = [res.output.find(m) for m in markers]
            self.assertTrue(
                all(p >= 0 for p in positions), f"missing marker in:\n{res.output}"
            )
            self.assertEqual(positions, sorted(positions), res.output)
            self.assertRegex(
                res.output,
                r"the task rehearsal runs in the background, its log target/ci-rehearsal/task\.log",
            )
            self.assertRegex(
                res.output,
                r"the containers rehearsal runs in the background, its log target/ci-rehearsal/containers\.log",
            )
            if res.rehearsal_shared is None:
                self.fail(f"missing rehearsal_shared:\n{res.output}")
            self.assertEqual(
                sorted(ln for ln in res.rehearsal_shared.splitlines() if ln),
                ["containers 4 1 unset unset unset", "task 4 1 unset unset unset"],
                res.output,
            )
            self.assertEqual(
                res.rehearsal_fits, "4 1 --containers --fits\n", res.output
            )
            self.assertRegex(
                res.output,
                r"check: the two rehearsals run at the same time \(of 36 CPUs and 64 GB, stubbed\)",
            )

        task_only = check_run("full")
        self.assertEqual(task_only.rehearsal_shared, "task 3 0 unset unset unset\n")
        self.assertIsNone(task_only.rehearsal_fits)

        alone = check_run("full", files=BOTH_FILES, work=install_only)
        self.assert_passes(alone, "full")
        self.assertEqual(
            alone.rehearsal_shared, "containers 1 1 unset unset unset\n", alone.output
        )

        inherited = {
            "SB_REHEARSAL_RUNNERS": "9",
            "SB_REHEARSAL_DRIVERS": "9",
            "SB_REHEARSAL_CPUS": "9",
            "SB_REHEARSAL_MEMORY_GB": "9",
            "SB_REHEARSAL_CGROUP": "/nonexistent",
        }
        with tempfile.TemporaryDirectory(prefix="meet-") as tmp:
            seq = check_run(
                "full",
                files=BOTH_FILES,
                work=BOTH_WORK,
                env={"REHEARSAL_MEET": tmp, "REHEARSAL_FITS": "1", **inherited},
            )
            self.assert_passes(seq, "full")
            self.assertRegex(seq.output, r"rehearsal stub: task ran alone")
            self.assertRegex(seq.output, r"rehearsal stub: containers ran alone")
            self.assertRegex(
                seq.output,
                r"check: the two rehearsals run one after the other: both at once leave a runner-sized share below its floor",
            )
            self.assertEqual(
                seq.rehearsal_shared,
                "task 3 0 unset unset unset\ncontainers 1 1 unset unset unset\n",
                seq.output,
            )
            self.assertEqual(
                seq.rehearsal_fits, "4 1 --containers --fits\n", seq.output
            )

        at_once = check_run("full", files=BOTH_FILES, work=BOTH_WORK, env=inherited)
        self.assert_passes(at_once, "full")
        if at_once.rehearsal_shared is None:
            self.fail(f"missing rehearsal_shared:\n{at_once.output}")
        self.assertEqual(
            sorted(ln for ln in at_once.rehearsal_shared.splitlines() if ln),
            ["containers 4 1 unset unset unset", "task 4 1 unset unset unset"],
            at_once.output,
        )

        unknown = check_run(
            "full", files=BOTH_FILES, work=BOTH_WORK, env={"REHEARSAL_FITS": "2"}
        )
        self.assert_refuses(unknown, 2, r"could not work out the rehearsals' shares")
        self.assertEqual(_rehearsals(unknown), [], unknown.output)

    def test_containers_rehearsal_failure_precedence(self) -> None:
        for task_st, cont_st, want in (
            ("1", "0", 1),
            ("0", "1", 1),
            ("2", "1", 1),
            ("1", "2", 1),
            ("2", "0", 2),
            ("0", "2", 2),
        ):
            res = check_run(
                "full",
                files=BOTH_FILES,
                work=BOTH_WORK,
                env={
                    "REHEARSAL_STATUS": task_st,
                    "REHEARSAL_STATUS_CONTAINERS": cont_st,
                },
            )
            self.assertEqual(
                res.status, want, f"task {task_st}, containers {cont_st}:\n{res.output}"
            )
            self.assertRegex(
                res.output,
                r"(?s)rehearsal stub: task\n.*== CI rehearsal: release\.yml's containers job.*rehearsal stub: containers\n",
            )
            self.assertNotRegex(res.output, r"check full: all passed")

        for task_st, want in (("1", 1), ("2", 2)):
            res = check_run(
                "full",
                files=BOTH_FILES,
                work=BOTH_WORK,
                env={
                    "REHEARSAL_FITS": "1",
                    "REHEARSAL_STATUS": task_st,
                    "REHEARSAL_STATUS_CONTAINERS": "0",
                },
            )
            self.assertEqual(res.status, want, res.output)
            self.assertEqual(_rehearsals(res), ["--arch amd64 --base HEAD"], res.output)
            self.assertRegex(
                res.output,
                rf"(?s)== CI rehearsal: release\.yml's containers job.*skipped: the CI rehearsal did not pass \(exit {task_st}\), and the containers rehearsal runs after it",
            )
            self.assertNotRegex(res.output, r"check full: all passed")

    def test_stop_gate_ends_both_rehearsals_and_children(self) -> None:
        with tempfile.TemporaryDirectory(prefix="stop-") as tmp:
            d = Path(tmp)
            ready = d / "ready"
            mark = f"0.000{os.getpid():07d}{threading.get_ident()}9"
            try:
                res = check_run(
                    "full",
                    files=BOTH_FILES,
                    work=BOTH_WORK,
                    log_dir=d,
                    stop_when=ready,
                    env={
                        "STOP_RUN": str(ready),
                        "STOP_SLEEP": _which("sleep"),
                        "STOP_MARK": mark,
                        "STOP_PGREP": _which("pgrep"),
                        "STOP_WC": _which("wc"),
                        "TMPDIR": tmp,
                    },
                )
                self.assertEqual(
                    res.status, 143, f"check.sh did not end by signal:\n{res.output}"
                )
                self.assertEqual(
                    Path(f"{ready}.count").read_text(encoding="utf-8").strip(),
                    "2",
                    f"rehearsals' children not running:\n{res.output}",
                )
                self.assertRegex(
                    res.output,
                    r"check: waiting for the rehearsals to remove their containers",
                )
                for _ in range(50):
                    if not _marked_pids(mark):
                        break
                    time.sleep(0.1)
                self.assertEqual(
                    _marked_pids(mark),
                    [],
                    f"rehearsal child outlived gate:\n{res.output}",
                )
            finally:
                for pid in _marked_pids(mark):
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass

    def test_hangup_systemd_test_gating(self) -> None:
        for path in ("crates/foo/src/lib.rs", "scripts/x.sh"):
            res = check_run("full", work={path: "// changed\n"})
            self.assert_passes(res, "full")
            self.assertEqual(_hangup_runs(res), 1, f"{path}:\n{res.output}")
            self.assertRegex(
                _step_output(res.output, "hangup's session-scope test"),
                r"RESULT: a_session_scope_stop_takes_the_grace stubbed",
            )
        self.assertEqual(_hangup_runs(check_run("full")), 1)
        self.assertEqual(
            _hangup_runs(check_run("full", env={"GITHUB_ACTIONS": "true"})), 1
        )

        not_root = check_run(
            "full",
            work={"crates/foo/src/lib.rs": "// changed\n"},
            env={"STUB_UID": "1000"},
        )
        self.assert_passes(not_root, "full")
        self.assertEqual(_hangup_runs(not_root), 0, not_root.output)
        self.assertRegex(
            not_root.output, r"skipped: the systemd hangup test needs root"
        )

        other = check_run(
            "full", work={".github/workflows/ci.yml": "on: push\n# changed\n"}
        )
        self.assert_passes(other, "full")
        self.assertEqual(_hangup_runs(other), 0, other.output)
        self.assertRegex(
            other.output,
            r"skipped: nothing under crates/ or scripts/ changed since HEAD",
        )

        work = {"crates/foo/src/lib.rs": "// changed\n"}
        self.assertEqual(_hangup_runs(check_run("task", work=work)), 0)

        arm = check_run(
            "full", work=work, arch="aarch64", versions={"cross": None, "docker": None}
        )
        self.assert_passes(arm, "full")
        self.assertEqual(_hangup_runs(arm), 0, arm.output)
        self.assertRegex(
            arm.output, r"skipped: the systemd hangup test runs on an x86_64 host"
        )

        self.assert_refuses(
            check_run("full", work=work, env={"HANGUP_STATUS": "1"}),
            1,
            r"RESULT: a_session_scope_stop_takes_the_grace stubbed",
        )
        self.assert_refuses(
            check_run("full", work=work, env={"HANGUP_STATUS": "2"}),
            2,
            r"check: the systemd hangup test could not run",
        )


if __name__ == "__main__":
    unittest.main()
