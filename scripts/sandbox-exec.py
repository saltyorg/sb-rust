#!/usr/bin/env python3
"""Fast Linux mount/net/pid sandbox helper for scripts/check.sh.

Invoked inside `unshare --mount --net [--pid --fork --kill-child --mount-proc]
--propagation private` to set up the read-only host view with private /tmp,
/dev/shm, /dev/mqueue, read-only /run and /proc/sys, and loopback up using
direct Linux mount(2) and ioctl(2) syscalls instead of ~100 mount(8) forks.

Usage:
  python3 -B scripts/sandbox-exec.py <own_pid_ns:0|1> <num_dirs> <dir...> <cmd...>
"""

from __future__ import annotations

import ctypes
import ctypes.util
import errno
import fcntl
import os
import re
import signal
import socket
import struct
import sys
from pathlib import Path
from typing import NoReturn

# Linux mount(2) flags (<linux/mount.h>).
MS_RDONLY = 1
MS_NOSUID = 2
MS_NODEV = 4
MS_NOEXEC = 8
MS_SYNCHRONOUS = 16
MS_REMOUNT = 32
MS_MANDLOCK = 64
MS_DIRSYNC = 128
MS_NOATIME = 1024
MS_NODIRATIME = 2048
MS_BIND = 4096
MS_NOSYMFOLLOW = 256
MS_MOVE = 8192
MS_REC = 16384
MS_RELATIME = 1 << 21
MS_STRICTATIME = 1 << 24
MS_LAZYTIME = 1 << 25

VFS_OPT_FLAGS: dict[str, int] = {
    "ro": MS_RDONLY,
    "nosuid": MS_NOSUID,
    "nodev": MS_NODEV,
    "noexec": MS_NOEXEC,
    "sync": MS_SYNCHRONOUS,
    "mand": MS_MANDLOCK,
    "dirsync": MS_DIRSYNC,
    "nosymfollow": MS_NOSYMFOLLOW,
    "noatime": MS_NOATIME,
    "nodiratime": MS_NODIRATIME,
    "relatime": MS_RELATIME,
    "strictatime": MS_STRICTATIME,
    "lazytime": MS_LAZYTIME,
}

# <linux/sockios.h> / <net/if.h>
SIOCGIFFLAGS = 0x8913
SIOCSIFFLAGS = 0x8914
IFF_UP = 0x1

_LIBC_NAME = ctypes.util.find_library("c") or "libc.so.6"
_LIBC = ctypes.CDLL(_LIBC_NAME, use_errno=True)
_LIBC.mount.argtypes = [
    ctypes.c_char_p,
    ctypes.c_char_p,
    ctypes.c_char_p,
    ctypes.c_ulong,
    ctypes.c_char_p,
]
_LIBC.mount.restype = ctypes.c_int

_OCTAL_RE = re.compile(r"\\([0-7]{3})")


def fail(msg: str) -> NoReturn:
    print(f"check: the sandbox {msg}", file=sys.stderr, flush=True)
    sys.exit(125)


def sys_mount(
    source: str | None,
    target: str,
    fstype: str | None,
    flags: int,
    data: str | None = None,
) -> None:
    rc = _LIBC.mount(
        None if source is None else os.fsencode(source),
        os.fsencode(target),
        None if fstype is None else fstype.encode("ascii"),
        ctypes.c_ulong(flags),
        None if data is None else data.encode("utf-8"),
    )
    if rc != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), target)


def bring_up_lo() -> None:
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            ifreq = struct.pack("16sH14x", b"lo", 0)
            res = fcntl.ioctl(sock.fileno(), SIOCGIFFLAGS, ifreq)
            flags = struct.unpack("16sH14x", res)[1]
            ifreq_up = struct.pack("16sH14x", b"lo", flags | IFF_UP)
            fcntl.ioctl(sock.fileno(), SIOCSIFFLAGS, ifreq_up)
    except OSError as exc:
        fail(f"could not bring up loopback: {exc}")


def unescape_mountinfo(field: str) -> str:
    return _OCTAL_RE.sub(lambda m: chr(int(m.group(1), 8)), field)


def read_mountinfo() -> list[tuple[str, str, bool, int]]:
    """Return [(mount_id, mount_point, writable, vfs_flags)] in mount order."""
    raw = (
        Path("/proc/self/mountinfo")
        .read_bytes()
        .decode("utf-8", errors="surrogateescape")
    )
    entries: list[tuple[str, str, bool, int]] = []
    for line in raw.splitlines():
        if not line:
            continue
        fields = line.split(" ")
        if len(fields) < 6 or not fields[0].isdigit():
            fail(f"could not read the mount table: {line}")
        mp = unescape_mountinfo(fields[4])
        if not mp.startswith("/"):
            fail(f"could not read the mount table: {line}")
        opts = fields[5].split(",")
        writable = "ro" not in opts
        flags = 0
        for opt in opts:
            flags |= VFS_OPT_FLAGS.get(opt, 0)
        entries.append((fields[0], mp, writable, flags))
    return entries


def mount_gone(mount_id: str) -> bool:
    raw = (
        Path("/proc/self/mountinfo")
        .read_bytes()
        .decode("utf-8", errors="surrogateescape")
    )
    prefix = f"{mount_id} "
    return not any(line.startswith(prefix) for line in raw.splitlines())


def compute_covered(points: list[str]) -> list[bool]:
    """Return True for mount i iff a later mount j covers point[i]."""
    n = len(points)
    covered = [False] * n
    # Walk from last to first maintaining exact points and ancestor prefixes.
    later_points: set[str] = set()
    has_root = False
    for i in range(n - 1, -1, -1):
        mp = points[i]
        if has_root or mp in later_points:
            covered[i] = True
        else:
            # Check all ancestor directories of mp (depth is typically <= 8).
            pos = mp.rfind("/")
            while pos > 0:
                if mp[:pos] in later_points:
                    covered[i] = True
                    break
                pos = mp.rfind("/", 0, pos)
        if mp == "/":
            has_root = True
        later_points.add(mp)
    return covered


def is_kept(mp: str, dirs: list[str]) -> bool:
    for d in (*dirs, "/dev/pts", "/dev/shm", "/dev/mqueue"):  # nosec B108 # private sandbox tmpfs mount points
        if mp == d or mp.startswith(f"{d}/"):
            return True
    if (
        (mp == "/proc" or mp.startswith("/proc/"))
        and mp != "/proc/sys"
        and not mp.startswith("/proc/sys/")
    ):
        return True
    return mp == "/tmp"  # nosec B108 # private tmpfs mount point


def run_as_pid1(cmd: list[str]) -> NoReturn:
    """Spawn cmd as child of PID 1, forward signals, reap orphans, exit with child status."""
    child_pid: list[int | None] = [None]
    pending: list[int] = []

    def _forward(signum: int, _frame: object) -> None:
        target = child_pid[0]
        if target is None:
            pending.append(signum)
            return
        try:
            os.kill(target, signum)
        except OSError:
            pass

    # Install forwarding handlers before fork so PID 1 never misses a signal
    # arriving immediately after child creation.
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, _forward)

    pid = os.fork()
    if pid == 0:
        for sig in (signal.SIGINT, signal.SIGQUIT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, signal.SIG_DFL)
        try:
            os.execvp(cmd[0], cmd)  # nosec B606 # executes verified sandbox command argv
        except OSError as exc:
            print(
                f"check: the sandbox could not exec {cmd[0]}: {exc}",
                file=sys.stderr,
                flush=True,
            )
            os._exit(127 if exc.errno == errno.ENOENT else 126)

    child_pid[0] = pid
    for signum in pending:
        try:
            os.kill(pid, signum)
        except OSError:
            pass

    child_status: int | None = None
    while True:
        try:
            waited_pid, wstatus = os.waitpid(-1, 0)
        except InterruptedError:
            continue
        except ChildProcessError:
            break
        if waited_pid == pid:
            child_status = wstatus
            break

    if child_status is None:
        sys.exit(1)
    if os.WIFEXITED(child_status):
        sys.exit(os.WEXITSTATUS(child_status))
    if os.WIFSIGNALED(child_status):
        sys.exit(128 + os.WTERMSIG(child_status))
    sys.exit(1)


def main(argv: list[str]) -> NoReturn:
    if len(argv) < 3:
        fail("usage: sandbox-exec.py <own> <n> <dirs...> <cmd...>")
    own = int(argv[0])
    n = int(argv[1])
    dirs = argv[2 : 2 + n]
    cmd = argv[2 + n :]
    if not cmd:
        fail("missing command")

    for d in dirs:
        if not d.startswith("/") or d == "/":
            fail(f"refuses the writable directory '{d}'")

    pwd = os.environ.get("PWD") or os.getcwd()
    need = [*dirs, pwd, os.environ.get("HOME", "")]
    need.extend(os.environ.get("PATH", "").split(":"))

    back_set: set[str] = set()
    for p in need:
        if not p or not os.path.isdir(p):
            continue
        try:
            real = os.path.realpath(p)
        except OSError:
            continue
        if real.startswith("/tmp/"):  # nosec B108 # mirrors host /tmp paths into private tmpfs
            back_set.add(real)
    # Byte-order sort puts outer directories before nested ones.
    back = sorted(back_set)

    # Build private /tmp on /run, bind back needed paths, then move over /tmp.
    try:
        sys_mount("sb-tmp", "/run", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777,size=4g")
    except OSError as exc:
        fail(f"could not make a private /tmp: {exc}")

    for p in back:
        rel = p[len("/tmp/") :]  # nosec B108 # relative path under /tmp
        dst = f"/run/{rel}"
        try:
            os.makedirs(dst, exist_ok=True)
            sys_mount(p, dst, None, MS_BIND | MS_REC)
        except OSError as exc:
            fail(f"could not bind {p} back: {exc}")

    try:
        sys_mount("/run", "/tmp", None, MS_MOVE)  # nosec B108 # move private tmpfs onto /tmp
    except OSError as exc:
        fail(f"could not put the private /tmp in place: {exc}")

    for d in dirs:
        if d.startswith("/tmp/"):  # nosec B108 # already bound back into private /tmp
            continue
        try:
            sys_mount(d, d, None, MS_BIND)
        except OSError as exc:
            fail(f"could not bind {d}: {exc}")

    try:
        sys_mount("sb-shm", "/dev/shm", "tmpfs", MS_NOSUID | MS_NODEV, "size=256m")  # nosec B108 # private /dev/shm
    except OSError as exc:
        fail(f"could not cover /dev/shm: {exc}")

    if os.path.isdir("/dev/mqueue"):
        try:
            sys_mount(
                "sb-mqueue",
                "/dev/mqueue",
                "tmpfs",
                MS_NOSUID | MS_NODEV | MS_NOEXEC,
                "size=4k",
            )
        except OSError as exc:
            fail(f"could not cover /dev/mqueue: {exc}")

    # Remount every uncovered, non-kept mount read-only.
    entries = read_mountinfo()
    covered = compute_covered([e[1] for e in entries])
    for i, (mid, mp, writable, vfs_flags) in enumerate(entries):
        if is_kept(mp, dirs) or covered[i]:
            continue
        if not writable:
            continue
        if not os.path.exists(mp):
            if mount_gone(mid):
                continue
            fail(f"can't reach {mp}, which no later mount covers")
        try:
            sys_mount(None, mp, None, vfs_flags | MS_BIND | MS_REMOUNT | MS_RDONLY)
        except OSError as exc:
            if mount_gone(mid):
                continue
            fail(f"could not make {mp} read-only: {exc}")

    # Bind /proc/sys and /proc/sysrq-trigger read-only while preserving the
    # underlying mount's VFS flags (nosuid, nodev, noexec, relatime, etc.) so
    # locked flags in containers/user namespaces never fail with EPERM.
    proc_flags = 0
    for _mid, mp, _writable, vfs_flags in entries:
        if mp == "/proc":
            proc_flags = vfs_flags
    for d in ("/proc/sys", "/proc/sysrq-trigger"):
        d_flags = proc_flags
        for _mid, mp, _writable, vfs_flags in entries:
            if mp == d:
                d_flags = vfs_flags
        try:
            sys_mount(d, d, None, MS_BIND)
            sys_mount(None, d, None, d_flags | MS_BIND | MS_REMOUNT | MS_RDONLY)
        except OSError as exc:
            fail(f"could not make {d} read-only: {exc}")

    try:
        sys_mount(
            "sb-sandbox",
            "/run",
            "tmpfs",
            MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC,
            "size=4k",
        )
    except OSError as exc:
        fail(f"could not cover /run: {exc}")

    bring_up_lo()

    # Final verification: zero unexpected writable mounts remain.
    verify = read_mountinfo()
    verify_covered = compute_covered([e[1] for e in verify])
    for i, (_mid, mp, writable, _vfs_flags) in enumerate(verify):
        if not writable or verify_covered[i]:
            continue
        if mp in ("/proc/sys", "/proc/sysrq-trigger") or mp.startswith("/proc/sys/"):
            fail(f"left {mp} writable")
        if not is_kept(mp, dirs):
            fail(f"left {mp} writable")

    try:
        os.chdir(pwd)
    except OSError as exc:
        fail(f"could not enter {pwd} again: {exc}")

    if not own:
        try:
            os.execvp(cmd[0], cmd)  # nosec B606 # executes verified sandbox command argv
        except OSError as exc:
            print(
                f"check: the sandbox could not exec {cmd[0]}: {exc}",
                file=sys.stderr,
                flush=True,
            )
            sys.exit(127 if exc.errno == errno.ENOENT else 126)
    run_as_pid1(cmd)


if __name__ == "__main__":
    main(sys.argv[1:])
