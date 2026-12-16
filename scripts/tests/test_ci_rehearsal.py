"""Tests for scripts/ci-rehearsal.sh resource splitting, cgroup reading, and image locking."""

from __future__ import annotations

import hashlib
import os
import re
import shutil
import subprocess  # nosec B404 # test runs scripts/ci-rehearsal.sh with stubbed docker
import tempfile
import time
import unittest
from dataclasses import dataclass
from pathlib import Path

from harness import SCRATCH_BASE_ENV, SCRIPTS_DIR, _git

GIB = 1024**3

DOCKER_STUB = (
    "#!/bin/bash\n"
    'echo "$(date +%s.%N) $*" >>"$DOCKER_LOG"\n'
    'img() { echo "$DRY/img-${1//[:\\/]/_}"; }\n'
    'case "$1 $2" in "image inspect") [[ -e $(img "$3") ]]; exit ;; esac\n'
    "case $1 in\n"
    'commit) : >"$(img "$3")"; exit 0 ;;\n'
    "inspect) echo true; exit 0 ;;\n"
    "run)\n"
    '  if [[ " $* " == *" runners "* ]]; then\n'
    '    if [[ " $* " == *release.yml* ]]; then echo "ubuntu-24.04 24.04 amd64"; exit 0; fi\n'
    '    printf \'%s\\n\' "ubuntu-22.04 22.04 amd64" "ubuntu-24.04 24.04 amd64" "ubuntu-26.04 26.04 amd64" "ubuntu-24.04-arm 24.04 arm64"; exit 0\n'
    "  fi\n"
    '  if [[ " $* " =~ \\ --name\\ sb-rehearsal-build-[0-9]+-([0-9.]+)- ]]; then\n'
    '    r=${BASH_REMATCH[1]}; v=BUILD_SLOW_${r//./_}; [[ -z ${!v:-} ]] || sleep "${!v}"\n'
    '    if [[ $r == "${BUILD_GATED:-none}" ]]; then n=0; while [[ ! -e $BUILD_GATE ]] && ((n++ < 200)); do sleep 0.05; done; fi\n'
    "  fi\n"
    '  [[ " $* " == *" -d "* ]] || sleep 0.1; exit 0 ;;\n'
    "esac\n"
    "exit 0\n"
)


@dataclass(frozen=True)
class DockerCall:
    at: float
    args: str


class RehearsalFixture:
    def __init__(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="rehearsal-")
        self.dir = Path(self._tmp.name)
        self.repo = self.dir / "repo"
        self.bin = self.dir / "bin"
        self.dry = self.dir / "dry"
        self.cg = self.dir / "cg"
        for d in (self.repo, self.bin, self.dry, self.cg):
            d.mkdir(parents=True, exist_ok=True)
        for rel in (
            "ci-rehearsal.sh",
            "ci-rehearsal/provision.sh",
            "ci-rehearsal/rootfs.sh",
        ):
            dst = self.repo / "scripts" / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(
                (SCRIPTS_DIR / rel).read_text(encoding="utf-8"), encoding="utf-8"
            )
            dst.chmod(0o755)
        docker_bin = self.bin / "docker"
        docker_bin.write_text(DOCKER_STUB, encoding="utf-8")
        docker_bin.chmod(0o755)
        real_uname = shutil.which("uname")
        if not real_uname:
            raise RuntimeError("uname not found")
        uname_bin = self.bin / "uname"
        uname_bin.write_text(
            '#!/bin/sh\nif [ "$*" = -m ]; then echo "${STUB_ARCH:-x86_64}"; exit 0; fi\n'
            f'exec "{real_uname}" "$@"\n',
            encoding="utf-8",
        )
        uname_bin.chmod(0o755)
        self._scratch = {
            **SCRATCH_BASE_ENV,
            "HOME": str(self.dir),
            "XDG_CONFIG_HOME": str(self.dir),
        }
        _git(self.repo, self._scratch, "init", "-q")
        _git(self.repo, self._scratch, "add", "-A")
        _git(
            self.repo,
            self._scratch,
            "-c",
            "user.name=test",
            "-c",
            "user.email=test",
            "commit",
            "-q",
            "-m",
            "chore: base",
        )

    def cleanup(self) -> None:
        self._tmp.cleanup()

    def limits(self, cpus: int | None, gb: int | None) -> None:
        (self.cg / "cpu.max").write_text(
            ("max" if cpus is None else str(cpus * 100000)) + " 100000\n",
            encoding="utf-8",
        )
        (self.cg / "memory.max").write_text(
            ("max" if gb is None else str(gb * GIB)) + "\n",
            encoding="utf-8",
        )

    def run_env(self, extra: dict[str, str] | None = None) -> dict[str, str]:
        return {
            **self._scratch,
            "PATH": f"{self.bin}:{os.environ.get('PATH', '')}",
            "DRY": str(self.dry),
            "DOCKER_LOG": str(self.dir / "docker.log"),
            "SB_REHEARSAL_CGROUP": str(self.cg),
            **(extra or {}),
        }

    def clear_log(self) -> None:
        log = self.dir / "docker.log"
        if log.exists():
            log.unlink()

    def calls(self) -> list[DockerCall]:
        log = self.dir / "docker.log"
        if not log.exists():
            return []
        out: list[DockerCall] = []
        for line in log.read_text(encoding="utf-8").splitlines():
            if not line:
                continue
            ts, args = line.split(" ", 1)
            out.append(DockerCall(at=float(ts), args=args))
        return out

    def run(
        self, args: list[str], extra: dict[str, str] | None = None
    ) -> tuple[int, str]:
        proc = subprocess.run(  # nosec B603 B607 # runs ci-rehearsal.sh with stubbed docker
            ["bash", "scripts/ci-rehearsal.sh", *args],
            cwd=self.repo,
            env=self.run_env(extra),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return proc.returncode, proc.stdout + proc.stderr

    def present(self, tag: str) -> None:
        safe = re.sub(r"[:/]", "_", tag)
        (self.dry / f"img-{safe}").write_text("", encoding="utf-8")


def _caps_of(args: str) -> str:
    cm = re.search(r"--cpus=(\S+)", args)
    mm = re.search(r"--memory=(\S+)", args)
    return f"{cm.group(1) if cm else '-'} {mm.group(1) if mm else '-'}"


def _runner_runs(calls: list[DockerCall]) -> list[DockerCall]:
    return [
        c
        for c in calls
        if re.match(r"^run --rm --init --name sb-rehearsal-\d+-ubuntu-", c.args)
    ]


class CiRehearsalTest(unittest.TestCase):
    def test_resource_splitting_and_caps(self) -> None:
        fix = RehearsalFixture()
        try:
            fix.limits(36, 64)
            st, out = fix.run(["--arch", "amd64"])
            self.assertEqual(st, 0, out)
            self.assertRegex(
                out,
                r"of 36 CPUs and 64 GB, 3 runner-sized share\(s\) at 12 CPUs and 21 GB each",
            )
            self.assertEqual(
                [_caps_of(c.args) for c in _runner_runs(fix.calls())],
                ["12 21g"] * 3,
                out,
            )
            builds = [c for c in fix.calls() if " --name sb-rehearsal-build-" in c.args]
            self.assertEqual(len(builds), 4, out)
            for call in builds:
                self.assertRegex(call.args, r"^run --init --name sb-rehearsal-build-")

            def dind_caps(calls: list[DockerCall]) -> list[str]:
                return [
                    _caps_of(c.args)
                    for c in calls
                    if re.search(
                        r" --name sb-rehearsal-\d+-ubuntu-24\.04-dind ", c.args
                    )
                ]

            shared = {"SB_REHEARSAL_RUNNERS": "4", "SB_REHEARSAL_DRIVERS": "1"}
            fix.clear_log()
            st, out = fix.run(["--containers"], shared)
            self.assertEqual(st, 0, out)
            self.assertRegex(
                out,
                r"4 runner-sized share\(s\) at 8 CPUs and 15 GB each, the sidecar's at 10 CPUs and 15 GB, 1 driver\(s\) at 2 CPUs and 4 GB",
            )
            calls = fix.calls()
            self.assertEqual(
                [_caps_of(c.args) for c in _runner_runs(calls)], ["2 4g"], out
            )
            self.assertEqual(dind_caps(calls), ["10 15g"], out)

            fix.limits(36, 160)
            fix.clear_log()
            st, out = fix.run(["--containers"], shared)
            self.assertEqual(st, 0, out)
            self.assertRegex(
                out,
                r"of 36 CPUs and 160 GB, 4 runner-sized share\(s\) at 8 CPUs and 32 GB each, the sidecar's at 10 CPUs and 32 GB",
            )
            self.assertEqual(dind_caps(fix.calls()), ["10 32g"], out)

            fix.limits(36, 64)
            fix.clear_log()
            st, out = fix.run(["--containers"])
            self.assertEqual(st, 0, out)
            self.assertEqual(dind_caps(fix.calls()), ["34 32g"], out)

            fix.limits(36, 200)
            _, out = fix.run(["--fits"])
            self.assertRegex(
                out, r"3 runner-sized share\(s\) at 12 CPUs and 32 GB each"
            )

            fix.limits(None, None)
            nproc_proc = subprocess.run(  # nosec B603 B607 # reads host CPU count
                ["nproc", "--all"], capture_output=True, text=True, check=True
            )
            cpus = int(nproc_proc.stdout.strip())
            mem_m = re.search(
                r"^MemTotal:\s+(\d+)",
                Path("/proc/meminfo").read_text(encoding="utf-8"),
                re.MULTILINE,
            )
            if mem_m is None:
                self.fail("MemTotal not found in /proc/meminfo")
            gb = int(mem_m.group(1)) // 1024 // 1024 // 2
            each_gb = min(32, gb // 3)
            _, out = fix.run(["--fits"])
            self.assertRegex(
                out,
                rf"of {cpus // 2} CPUs and {gb} GB, 3 runner-sized share\(s\) at {(cpus // 2) // 3} CPUs and {each_gb} GB each",
            )
        finally:
            fix.cleanup()

    def test_non_x86_host_refused(self) -> None:
        fix = RehearsalFixture()
        try:
            fix.limits(36, 64)
            st, out = fix.run(["--arch", "amd64"], {"STUB_ARCH": "aarch64"})
            self.assertEqual(st, 2, out)
            self.assertRegex(
                out, r"runs on an x86_64 host \(arm64 is emulated from there\)"
            )
            self.assertEqual(fix.calls(), [], out)
        finally:
            fix.cleanup()

    def test_lowest_limits_on_cgroup_path(self) -> None:
        fix = RehearsalFixture()
        try:
            root = fix.dir / "cgroot"
            mid = root / "mid"
            leaf = mid / "leaf"
            leaf.mkdir(parents=True)
            for d in (root, mid, leaf):
                (d / "cgroup.controllers").write_text("cpu memory\n", encoding="utf-8")
            (root / "cpu.max").write_text("max 100000\n", encoding="utf-8")
            (mid / "cpu.max").write_text("100000 100000\n", encoding="utf-8")
            (mid / "memory.max").write_text(f"{2 * GIB}\n", encoding="utf-8")
            (leaf / "cpu.max").write_text("200000 100000\n", encoding="utf-8")
            (leaf / "memory.max").write_text(f"{GIB}\n", encoding="utf-8")
            st, out = fix.run(["--fits"], {"SB_REHEARSAL_CGROUP": str(leaf)})
            self.assertEqual(st, 1, out)
            self.assertRegex(out, r"ci-rehearsal: of 1 CPUs and 1 GB,")
        finally:
            fix.cleanup()

    def test_fits_floor_check(self) -> None:
        fix = RehearsalFixture()
        try:
            both = {"SB_REHEARSAL_RUNNERS": "4", "SB_REHEARSAL_DRIVERS": "1"}
            for cpus, gb, expected in (
                (18, 36, 0),
                (17, 36, 1),
                (18, 35, 1),
                (36, 64, 0),
            ):
                fix.limits(cpus, gb)
                st, out = fix.run(["--fits"], both)
                self.assertEqual(st, expected, f"{cpus} CPUs, {gb} GB:\n{out}")
            self.assertEqual(fix.calls(), [])
        finally:
            fix.cleanup()

    def test_below_floor_scales_concurrency_and_refuses_none(self) -> None:
        fix = RehearsalFixture()
        try:
            fix.limits(9, 64)
            st, out = fix.run(["--arch", "amd64"])
            self.assertEqual(st, 0, out)
            self.assertRegex(
                out,
                r"below a runner's floor of 4 CPUs and 8 GB; 2 at once at the floor",
            )
            self.assertEqual(
                [_caps_of(c.args) for c in _runner_runs(fix.calls())], ["4 8g"] * 3, out
            )
            self.assertRegex(
                out, r"ubuntu-2\d\.04: passed in 0 min\n.*ubuntu-26\.04: started"
            )

            fix.limits(17, 64)
            st, out = fix.run(
                ["--fits"], {"SB_REHEARSAL_RUNNERS": "4", "SB_REHEARSAL_DRIVERS": "1"}
            )
            self.assertEqual(st, 1, out)

            for cpus, gb in ((3, 64), (36, 7)):
                fix.clear_log()
                fix.limits(cpus, gb)
                st, out = fix.run(["--arch", "amd64"])
                self.assertEqual(st, 2, out)
                self.assertRegex(out, r"not even one runner gets it")
                self.assertEqual(fix.calls(), [], out)

            fix.clear_log()
            fix.limits(6, 12)
            st, out = fix.run(["--containers"])
            self.assertEqual(st, 0, out)
            dind = [
                _caps_of(c.args)
                for c in fix.calls()
                if re.search(r" --name sb-rehearsal-\d+-ubuntu-24\.04-dind ", c.args)
            ]
            self.assertEqual(dind, ["4 8g"], out)
            self.assertEqual(
                [_caps_of(c.args) for c in _runner_runs(fix.calls())], ["2 4g"], out
            )

            fix.limits(5, 64)
            st, out = fix.run(["--containers"])
            self.assertEqual(st, 2, out)
        finally:
            fix.cleanup()

    def test_malformed_or_impossible_shares_refused(self) -> None:
        fix = RehearsalFixture()
        try:
            fix.limits(36, 64)
            for extra, pat in (
                (
                    {"SB_REHEARSAL_RUNNERS": "0"},
                    r"SB_REHEARSAL_RUNNERS is a whole number",
                ),
                (
                    {"SB_REHEARSAL_RUNNERS": "08"},
                    r"SB_REHEARSAL_RUNNERS is a whole number",
                ),
                (
                    {"SB_REHEARSAL_DRIVERS": "x"},
                    r"SB_REHEARSAL_DRIVERS is a whole number",
                ),
                (
                    {"SB_REHEARSAL_RUNNERS": "2"},
                    r"count this run's own too \(3 and 0\)",
                ),
                (
                    {"SB_REHEARSAL_CPUS": "3"},
                    r"a runner needs 4 CPUs and 8 GB at least",
                ),
                (
                    {"SB_REHEARSAL_MEMORY_GB": "7"},
                    r"a runner needs 4 CPUs and 8 GB at least",
                ),
                ({"SB_REHEARSAL_CPUS": "many"}, r"are whole numbers"),
            ):
                st, out = fix.run(["--arch", "amd64"], extra)
                self.assertEqual(st, 2, f"{extra}:\n{out}")
                self.assertRegex(out, pat)
            _, out = fix.run(["--containers"], {"SB_REHEARSAL_DRIVERS": "0"})
            self.assertRegex(out, r"count this run's own too \(1 and 1\)")
            self.assertEqual(fix.calls(), [])
        finally:
            fix.cleanup()

    def test_concurrent_rehearsals_share_image_builds_with_locks(self) -> None:
        fix = RehearsalFixture()
        try:
            fix.limits(36, 64)
            gate = fix.dir / "go"
            stub_env = fix.run_env(
                {
                    "BUILD_SLOW_22_04": "2",
                    "BUILD_GATED": "24.04",
                    "BUILD_GATE": str(gate),
                }
            )
            script = (SCRIPTS_DIR / "ci-rehearsal.sh").read_text(encoding="utf-8")
            m_from = re.search(r"^LAUNCHER_FROM=(\S+)$", script, re.MULTILINE)
            m_pkgs = re.search(r'^LAUNCHER_PACKAGES="([^"]*)"$', script, re.MULTILINE)
            if m_from is None or m_pkgs is None:
                self.fail(
                    "missing LAUNCHER_FROM or LAUNCHER_PACKAGES in ci-rehearsal.sh"
                )
            digest = hashlib.sha256(
                f"{m_from.group(1)} {m_pkgs.group(1)}\n".encode()
            ).hexdigest()[:12]
            fix.present(f"sb-rust-rehearsal/launcher:{digest}")

            task_out = fix.dir / "task.out"
            cont_out = fix.dir / "containers.out"
            with task_out.open("wb") as tf, cont_out.open("wb") as cf:
                p_task = subprocess.Popen(  # nosec B603 B607 # runs concurrent rehearsal 1
                    ["bash", "scripts/ci-rehearsal.sh", "--arch", "amd64"],
                    cwd=fix.repo,
                    env=stub_env,
                    stdin=subprocess.DEVNULL,
                    stdout=tf,
                    stderr=subprocess.STDOUT,
                )
                p_cont = subprocess.Popen(  # nosec B603 B607 # runs concurrent rehearsal 2
                    ["bash", "scripts/ci-rehearsal.sh", "--containers"],
                    cwd=fix.repo,
                    env=stub_env,
                    stdin=subprocess.DEVNULL,
                    stdout=cf,
                    stderr=subprocess.STDOUT,
                )
                try:
                    for _ in range(400):
                        if "waiting for another rehearsal" in task_out.read_text(
                            encoding="utf-8", errors="replace"
                        ):
                            break
                        time.sleep(0.05)
                    gate.write_text("", encoding="utf-8")
                    self.assertEqual(
                        p_task.wait(timeout=60),
                        0,
                        task_out.read_text(encoding="utf-8", errors="replace"),
                    )
                    self.assertEqual(
                        p_cont.wait(timeout=60),
                        0,
                        cont_out.read_text(encoding="utf-8", errors="replace"),
                    )
                finally:
                    for p in (p_task, p_cont):
                        if p.poll() is None:
                            p.kill()
                            p.wait(timeout=5)

            t_txt = task_out.read_text(encoding="utf-8", errors="replace")
            c_txt = cont_out.read_text(encoding="utf-8", errors="replace")
            self.assertRegex(
                t_txt,
                r"waiting for another rehearsal to finish making sb-rust-rehearsal/runner:24\.04-amd64-",
            )
            self.assertNotRegex(c_txt, r"waiting")
            builds = []
            for call in fix.calls():
                if re.match(r"^run --init --name sb-rehearsal-build-", call.args):
                    m = re.search(r"sb-rehearsal-build-\d+-(\S+)", call.args)
                    if m is None:
                        self.fail(f"missing build target in {call.args!r}")
                    builds.append(m.group(1))
            self.assertEqual(
                sorted(builds),
                ["22.04-amd64", "24.04-amd64", "26.04-amd64"],
                t_txt + c_txt,
            )
        finally:
            fix.cleanup()


if __name__ == "__main__":
    unittest.main()
