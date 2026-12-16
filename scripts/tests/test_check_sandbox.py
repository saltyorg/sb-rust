"""Tests for scripts/check.sh pass sweeping, orphan cleanup, and mount/network/pid sandboxes."""

from __future__ import annotations

import os
import re
import shutil
import signal
import subprocess  # nosec B404 # test invokes bash/readlink/sleep for sandbox verification
import tempfile
import threading
import time
import unittest
from pathlib import Path

from harness import REPO_ROOT, GuardTestCase, check_run


def _which(tool: str) -> str:
    found = shutil.which(tool)
    if not found:
        raise RuntimeError(f"tool not found: {tool}")
    return found


def _pid_alive(pid: int) -> bool:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
    except OSError:
        return False
    return not bool(re.match(r"^\d+ \(.*\) Z ", stat))


def _start_time(pid: int) -> str:
    stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
    return stat.rsplit(") ", 1)[1].split(" ")[19]


def _writable_mounts(path: Path) -> list[str]:
    def unescape(text: str) -> str:
        return re.sub(r"\\([0-7]{3})", lambda m: chr(int(m.group(1), 8)), text)

    def label(mp: str) -> str:
        if re.search(r"/sb-mutants-\d+\.[^/]+$", mp):
            return "pass"
        if re.search(r"/sb-check\.[^/]+$", mp):
            return "run"
        if re.search(r"/target/mutants-run-\d+$", mp):
            return "output"
        if re.search(r"/repo/target$", mp):
            return "target"
        if re.search(r"/(test-logs|logs|sandbox-[^/]+|test-sandbox-[^/]+)$", mp):
            return "logs"
        return {
            "/proc": "proc",
            "/dev/pts": "pts",
            "/dev/shm": "shm",  # nosec B108 # mount-point name parsed from /proc/self/mountinfo
            "/dev/mqueue": "mqueue",
            "/tmp": "tmp",  # nosec B108 # mount-point name parsed from /proc/self/mountinfo
        }.get(mp, mp)

    mounts: list[tuple[str, bool]] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line:
            continue
        fields = line.split(" ")
        mounts.append((unescape(fields[4]), "ro" not in fields[5].split(",")))

    visible: list[str] = []
    for idx, (point, rw) in enumerate(mounts):
        if not rw:
            continue
        hidden = any(
            later == point or later == "/" or point.startswith(f"{later}/")
            for later, _ in mounts[idx + 1 :]
        )
        if not hidden:
            visible.append(label(point))
    return sorted(visible)


class CheckSandboxAndSweeperTest(GuardTestCase):
    def test_killed_run_pass_swept_by_next_run(self) -> None:
        with tempfile.TemporaryDirectory(prefix="leak-") as tmp:
            d = Path(tmp)
            pids = d / "pids"
            pids.write_text("", encoding="utf-8")
            started: list[int] = []
            try:
                killed = check_run(
                    "task",
                    work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                    log_dir=d,
                    env={
                        "LEAK_KILLED": str(pids),
                        "LEAK_KILL_SWEEPER": _which("pgrep"),
                        "LEAK_MKDIR": _which("mkdir"),
                        "LEAK_READLINK": _which("readlink"),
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
                self.assertEqual(killed.status, -signal.SIGKILL, killed.output)
                self.assertEqual(len(started), 1, killed.output)
                pass_tmp = Path(f"{pids}.tmpdir").read_text(encoding="utf-8").strip()
                self.assertTrue(
                    _pid_alive(started[0]) and Path(pass_tmp).exists(),
                    f"nothing left to sweep:\n{killed.output}",
                )

                nxt = check_run("fast", env={"TMPDIR": tmp})
                self.assert_passes(nxt, "fast")
                for _ in range(50):
                    if not _pid_alive(started[0]):
                        break
                    time.sleep(0.1)
                self.assertFalse(
                    _pid_alive(started[0]),
                    f"leaked shell {started[0]} still running:\n{nxt.output}",
                )
                self.assertFalse(
                    Path(pass_tmp).exists(), f"pass directory left: {pass_tmp}"
                )
                self.assertRegex(
                    nxt.output, r"mutants: killed 1 process\(es\) the pass left running"
                )
                self.assertIn(
                    f"mutants: swept {pass_tmp}, left by a run that ended during its pass",
                    nxt.output,
                )
            finally:
                for pid in started:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass

    def test_killed_alone_cleaned_by_own_sweeper(self) -> None:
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
                        "LEAK_KILLED": str(pids),
                        "LEAK_MKDIR": _which("mkdir"),
                        "LEAK_READLINK": _which("readlink"),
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
                self.assertEqual(res.status, -signal.SIGKILL, res.output)
                self.assertEqual(len(started), 1, res.output)
                res_file = Path(f"{pids}.result")
                left = res_file.read_text(encoding="utf-8") if res_file.exists() else ""
                self.assertNotRegex(left, r"shell")
                self.assertNotRegex(left, r"copy")
                pass_tmp = Path(f"{pids}.tmpdir").read_text(encoding="utf-8").strip()
                self.assertFalse(
                    Path(pass_tmp).exists(), "pass directory left after kill"
                )
            finally:
                for pid in started:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass

    def test_pass_dir_ownership_respected_on_sweep(self) -> None:
        with tempfile.TemporaryDirectory(prefix="leak-") as tmp:
            d = Path(tmp)
            ended_proc = subprocess.Popen(["true"], stdin=subprocess.DEVNULL)  # nosec B603 B607 # obtains an exited PID
            ended_pid = ended_proc.pid
            ended_proc.wait()
            own_start = _start_time(os.getpid())
            cases: dict[str, str | None] = {
                "live": f"{os.getpid()} {own_start}\n",
                "unmarked": None,
                "reused": f"{os.getpid()} {int(own_start) + 1}\n",
                "ended": f"{ended_pid} 1\n",
                "link": f"{ended_pid} 1\n",
            }
            children: dict[str, subprocess.Popen[bytes]] = {}
            try:
                for name, owner in cases.items():
                    pass_dir = d / (
                        "linked" if name == "link" else f"sb-mutants-0.{name}"
                    )
                    (pass_dir / "copy").mkdir(parents=True, exist_ok=True)
                    if name == "link":
                        (d / "sb-mutants-0.link").symlink_to(pass_dir)
                    if owner is not None:
                        (pass_dir / "check-sh.pid").write_text(owner, encoding="utf-8")
                    children[name] = subprocess.Popen(  # nosec B603 B607 # decoy sleep in pass copy dir
                        ["sleep", "600"],
                        cwd=pass_dir / "copy",
                        start_new_session=True,
                        stdin=subprocess.DEVNULL,
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )

                res = check_run("fast", env={"TMPDIR": tmp})
                self.assert_passes(res, "fast")
                for _ in range(50):
                    if not _pid_alive(children["reused"].pid) and not _pid_alive(
                        children["ended"].pid
                    ):
                        break
                    time.sleep(0.1)
                for name in ("live", "unmarked", "link"):
                    self.assertTrue(
                        _pid_alive(children[name].pid),
                        f"{name} process was killed:\n{res.output}",
                    )
                    self.assertTrue(
                        (d / f"sb-mutants-0.{name}").exists()
                        or (d / f"sb-mutants-0.{name}").is_symlink()
                    )
                self.assertTrue((d / "linked").exists(), "linked target was removed")
                for name in ("reused", "ended"):
                    self.assertFalse(
                        _pid_alive(children[name].pid),
                        f"{name} process still running:\n{res.output}",
                    )
                    self.assertFalse(
                        (d / f"sb-mutants-0.{name}").exists(), f"{name} pass dir left"
                    )
            finally:
                for proc in children.values():
                    try:
                        os.kill(proc.pid, signal.SIGKILL)
                    except OSError:
                        pass
                    try:
                        proc.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        pass

    def test_kept_pass_directory_drops_check_sh_pid(self) -> None:
        with tempfile.TemporaryDirectory(prefix="leak-") as tmp:
            d = Path(tmp)
            pids = d / "pids"
            pids.write_text("", encoding="utf-8")

            def read_pids() -> list[int]:
                return [
                    int(ln)
                    for ln in pids.read_text(encoding="utf-8").splitlines()
                    if ln
                ]

            try:
                res = check_run(
                    "task",
                    work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                    log_dir=d,
                    env={
                        "LEAK_STUCK": str(pids),
                        "LEAK_MKDIR": _which("mkdir"),
                        "LEAK_SLEEP": _which("sleep"),
                        "TMPDIR": tmp,
                    },
                )
                self.assert_refuses(res, 2, r"check: processes left under ")
                pass_tmp = Path(
                    Path(f"{pids}.tmpdir").read_text(encoding="utf-8").strip()
                )
                self.assertTrue(
                    pass_tmp.exists(), f"pass directory not kept: {pass_tmp}"
                )
                self.assertFalse(
                    (pass_tmp / "check-sh.pid").exists(),
                    "kept pass directory still names check.sh",
                )
            finally:
                for pid in read_pids():
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass
                time.sleep(0.5)
                for pid in read_pids():
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except OSError:
                        pass

    def test_mutant_sandbox_isolation(self) -> None:
        (REPO_ROOT / "target").mkdir(parents=True, exist_ok=True)
        with (
            tempfile.TemporaryDirectory(prefix="sandbox-") as tmp,
            tempfile.TemporaryDirectory(
                prefix="sandbox-probe-", dir=REPO_ROOT / "target"
            ) as probe_str,
        ):
            d = Path(tmp)
            probe = Path(probe_str)
            result = d / "result"
            (probe / "before").write_text("writable outside the pass", encoding="utf-8")
            res = check_run(
                "task",
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                log_dir=d,
                env={
                    "SANDBOX_PROBE": str(probe),
                    "SANDBOX_RESULT": str(result),
                    "SANDBOX_MKDIR": _which("mkdir"),
                    "SANDBOX_READLINK": _which("readlink"),
                    "SANDBOX_LS": _which("ls"),
                },
            )
            self.assert_passes(res, "task")
            self.assertEqual(
                result.read_text(encoding="utf-8"),
                "host refused\ntmpdir ok\noutput ok\n",
                res.output,
            )
            self.assertFalse((probe / "written").exists(), "mutant wrote on host")
            self.assertEqual(
                _writable_mounts(Path(f"{result}.mountinfo")),
                ["logs", "mqueue", "output", "pass", "proc", "pts", "shm", "tmp"],
                res.output,
            )
            self.assertEqual(
                Path(f"{result}.run").read_text(encoding="utf-8"), "", res.output
            )
            own_net = os.readlink("/proc/self/ns/net")
            self.assertNotEqual(
                Path(f"{result}.net").read_text(encoding="utf-8").strip(), own_net
            )

    def test_test_sandbox_isolation(self) -> None:
        (REPO_ROOT / "target").mkdir(parents=True, exist_ok=True)
        tag = f"{os.getpid()}-{threading.get_ident()}"
        etc = Path(f"/etc/sb-gate-sandbox-probe-{tag}")
        tmp_child = f"sb-gate-sandbox-tmp-{tag}"
        try:
            with (
                tempfile.TemporaryDirectory(prefix="test-sandbox-") as tmp,
                tempfile.TemporaryDirectory(
                    prefix="test-sandbox-probe-", dir=REPO_ROOT / "target"
                ) as probe_str,
            ):
                d = Path(tmp)
                probe = Path(probe_str)
                result = d / "result"
                res = check_run(
                    "task",
                    work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                    log_dir=d,
                    env={
                        "TEST_SANDBOX_PROBE": str(probe),
                        "TEST_SANDBOX_ETC": str(etc),
                        "TEST_SANDBOX_RESULT": str(result),
                        "TEST_SANDBOX_TMP_CHILD": tmp_child,
                        "SANDBOX_READLINK": _which("readlink"),
                        "SANDBOX_LS": _which("ls"),
                        "SANDBOX_STAT": _which("stat"),
                    },
                )
                self.assert_passes(res, "task")
                subs = ("llvm-cov", "doc", "build", "release")
                expected_lines = sorted(
                    line
                    for sub in subs
                    for line in (
                        f"{sub} host refused",
                        f"{sub} etc refused",
                        f"{sub} tmpdir ok",
                        f"{sub} target ok",
                        f"{sub} tmp ok",
                    )
                )
                self.assertEqual(
                    sorted(result.read_text(encoding="utf-8").splitlines()),
                    expected_lines,
                    res.output,
                )
                self.assertFalse((probe / "written").exists(), "test wrote on host")
                self.assertFalse(etc.exists(), f"test wrote {etc}")
                host_tmp_child = Path("/tmp") / tmp_child  # nosec B108 # asserts host /tmp was NOT written
                self.assertFalse(host_tmp_child.exists(), "test wrote host /tmp")
                own_net = os.readlink("/proc/self/ns/net")
                own_pid = os.readlink("/proc/self/ns/pid")
                for sub in subs:
                    self.assertEqual(
                        _writable_mounts(Path(f"{result}.mountinfo.{sub}")),
                        [
                            "logs",
                            "mqueue",
                            "proc",
                            "pts",
                            "run",
                            "shm",
                            "target",
                            "tmp",
                        ],
                        f"{sub}\n{res.output}",
                    )
                    self.assertEqual(
                        Path(f"{result}.tmpmode.{sub}")
                        .read_text(encoding="utf-8")
                        .strip(),
                        "1777 0",
                        sub,
                    )
                    self.assertEqual(
                        Path(f"{result}.run.{sub}").read_text(encoding="utf-8"), "", sub
                    )
                    self.assertNotEqual(
                        Path(f"{result}.net.{sub}").read_text(encoding="utf-8").strip(),
                        own_net,
                        sub,
                    )
                    self.assertNotEqual(
                        Path(f"{result}.pid.{sub}").read_text(encoding="utf-8").strip(),
                        own_pid,
                        sub,
                    )
        finally:
            if etc.exists():
                etc.unlink()
            host_tmp = Path("/tmp") / tmp_child  # nosec B108 # cleanup only if isolation failed
            if host_tmp.exists():
                shutil.rmtree(host_tmp, ignore_errors=True)

    def test_mount_churn_does_not_stop_sandbox(self) -> None:
        (REPO_ROOT / "target").mkdir(parents=True, exist_ok=True)
        churn = Path(
            tempfile.mkdtemp(prefix="sandbox-churn-", dir=REPO_ROOT / "target")
        )
        stop = churn / "stop"
        script = (
            'cd "$1" || exit 1; k=0\n'
            'while [ ! -e stop ] && kill -0 "$2" 2>/dev/null && [ "$SECONDS" -lt 120 ]; do\n'
            '  for m in $(seq 1 40); do mkdir "m$k-$m" && mount -t tmpfs -o size=1m sb-churn "m$k-$m"; done\n'
            '  for m in $(seq 1 40); do umount "m$k-$m"; rmdir "m$k-$m"; done\n'
            "  k=$((k + 1))\n"
            "done\n"
            ": >done\n"
        )
        loop = subprocess.Popen(  # nosec B603 B607 # mounts/unmounts tmpfs under scratch dir
            ["bash", "-c", script, "churn", str(churn), str(os.getpid())],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            res = check_run("task", work={"crates/foo/src/lib.rs": "pub fn f() {}\n"})
            self.assert_passes(res, "task")
            self.assertNotRegex(res.output, r"check: the sandbox")
        finally:
            stop.write_text("", encoding="utf-8")
            deadline = time.monotonic() + 60.0
            while (
                not (churn / "done").exists()
                and loop.poll() is None
                and time.monotonic() < deadline
            ):
                time.sleep(0.1)
            if not (churn / "done").exists():
                loop.kill()
            loop.wait(timeout=5)
            subprocess.run(  # nosec B603 B607 # cleans up any leftover churn mounts
                [
                    "bash",
                    "-c",
                    (
                        'for m in "$1"/m*; do [ -d "$m" ] || continue; umount -R "$m" 2>/dev/null; rmdir "$m" 2>/dev/null; done; '
                        'rm -f "$1/stop" "$1/done"; rmdir "$1"'
                    ),
                    "clean",
                    str(churn),
                ],
                stdin=subprocess.DEVNULL,
                check=False,
            )

    def test_etc_write_fails_test_run(self) -> None:
        etc = Path(
            f"/etc/sb-gate-sandbox-probe-fail-{os.getpid()}-{threading.get_ident()}"
        )
        try:
            res = check_run(
                "task",
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
                env={"TEST_WRITES_ETC": str(etc)},
            )
            self.assertEqual(res.status, 101, res.output)
            self.assertRegex(
                res.output, rf"the test could not write {re.escape(str(etc))}"
            )
            self.assertFalse(etc.exists(), f"test wrote {etc}")
        finally:
            if etc.exists():
                etc.unlink()


if __name__ == "__main__":
    unittest.main()
