//! `/var/log/wtmp` read as util-linux `last` reads it (motd spec, "Last
//! login, from wtmp"; Difference 8; the maintainer, 2026-11-28): glibc's
//! `struct utmp` records, newest first, and the newest login with how it
//! ended, by `last`'s `process_wtmp_file` and `is_phantom` at v2.39.3
//! (<https://github.com/util-linux/util-linux/blob/v2.39.3/login-utils/last.c>;
//! the same rules in v2.37.2 and v2.41.3).
//!
//! The decoder is sb's own: the format is glibc's, its layout fixed per
//! architecture, and the rules over it are `last`'s, which no crate has.
//! Why not utmp-rs 0.4.0: its last release is 2024-09-27, with 11,885
//! downloads in 90 days and 3 dependents (crates.io, 2026-11-28); it reads
//! amd64's `tv_sec` signed where glibc 2.43 writes it unsigned, fails an
//! entry whose user isn't UTF-8, and would add the `time` crate and
//! zerocopy 0.7 (motd spec, "Considered and not used").

use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};

/// glibc's `struct utmp` on this architecture: its size, and `ut_tv`'s
/// seconds (glibc's `bits/utmp.h`; compiled with each release's glibc,
/// 2.35, 2.39 and 2.43: the platform note). amd64 has
/// `__WORDSIZE_TIME64_COMPAT32`: 384 bytes, `tv_sec` 4 bytes at 340,
/// `__uint32_t` from glibc 2.40 (`int32_t` before, the same for every time
/// before 2038), so read unsigned.
#[cfg(target_arch = "x86_64")]
mod layout {
    pub const SIZE: usize = 384;

    pub fn time(record: &[u8]) -> i64 {
        i64::from(u32::from_ne_bytes([
            record[340],
            record[341],
            record[342],
            record[343],
        ]))
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn set_time(record: &mut [u8], time: i64) {
        let time = u32::try_from(time).expect("a 32-bit time");
        record[340..344].copy_from_slice(&time.to_ne_bytes());
    }
}

/// arm64 has no `__WORDSIZE_TIME64_COMPAT32`: 400 bytes, an 8-byte
/// `ut_session` at 336 and a 64-bit `struct timeval` at 344.
#[cfg(target_arch = "aarch64")]
mod layout {
    pub const SIZE: usize = 400;

    pub fn time(record: &[u8]) -> i64 {
        let mut seconds = [0; 8];
        seconds.copy_from_slice(&record[344..352]);
        i64::from_ne_bytes(seconds)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn set_time(record: &mut [u8], time: i64) {
        record[344..352].copy_from_slice(&time.to_ne_bytes());
    }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("wtmp's record layout is known for x86_64 and aarch64 alone (sb's targets)");

/// The record's size on this architecture.
pub(crate) const RECORD: usize = layout::SIZE;

// The fields both layouts share (glibc's `bits/utmp.h`).
const PID: usize = 4;
const LINE: std::ops::Range<usize> = 8..40;
const USER: std::ops::Range<usize> = 44..76;
const HOST: std::ops::Range<usize> = 76..332;

// `ut_type`'s values (glibc's `bits/utmp.h`), and last.c's own
// `SHUTDOWN_TIME`.
const RUN_LVL: i16 = 1;
const BOOT_TIME: i16 = 2;
const NEW_TIME: i16 = 3;
const OLD_TIME: i16 = 4;
const USER_PROCESS: i16 = 7;
const DEAD_PROCESS: i16 = 8;
const SHUTDOWN_TIME: i16 = 254;

/// One record's fields that `last` reads, each text up to its first NUL
/// (`last`'s `mem2strcpy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub kind: i16,
    /// `ut_pid` as `last` prints it (`%u`).
    pub pid: u32,
    pub line: Vec<u8>,
    pub user: Vec<u8>,
    pub host: Vec<u8>,
    /// Seconds since the epoch.
    pub time: i64,
}

impl Record {
    fn decode(bytes: &[u8]) -> Self {
        let text = |range: std::ops::Range<usize>| {
            let field = &bytes[range];
            let end = memchr::memchr(0, field).unwrap_or(field.len());
            field[..end].to_vec()
        };
        Self {
            kind: i16::from_ne_bytes([bytes[0], bytes[1]]),
            pid: u32::from_ne_bytes([bytes[PID], bytes[PID + 1], bytes[PID + 2], bytes[PID + 3]]),
            line: text(LINE),
            user: text(USER),
            host: text(HOST),
            time: layout::time(bytes),
        }
    }

    /// The type `last` gives the record before its switch: a `~` line is
    /// a shutdown, a boot or a run level by its user; otherwise a record
    /// with a user and a line that isn't a logout or a getty's `LOGIN` is a
    /// login, one without a user a logout, and `date`'s are clock changes.
    fn corrected(&self) -> i16 {
        if self.line.starts_with(b"~") {
            return if self.user.starts_with(b"shutdown") {
                SHUTDOWN_TIME
            } else if self.user.starts_with(b"reboot") {
                BOOT_TIME
            } else if self.user.starts_with(b"runlevel") {
                RUN_LVL
            } else {
                self.kind
            };
        }
        let mut kind = self.kind;
        if kind != DEAD_PROCESS
            && !self.user.is_empty()
            && !self.line.is_empty()
            && !self.user.starts_with(b"LOGIN")
        {
            kind = USER_PROCESS;
        }
        if self.user.is_empty() {
            kind = DEAD_PROCESS;
        }
        if self.user.starts_with(b"date") {
            match self.line.first() {
                Some(b'|') => kind = OLD_TIME,
                Some(b'{') => kind = NEW_TIME,
                _ => {}
            }
        }
        kind
    }
}

/// How the newest login ended (`last`'s `list` cases).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// Its logout, at this time.
    Logout(i64),
    /// A shutdown came first, at this time.
    Down(i64),
    /// A boot came first with no shutdown before it, at this time.
    Crash(i64),
    StillLoggedIn,
    /// No end recorded, and its session is gone (`is_phantom`).
    Gone,
}

/// The newest login and its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Login {
    pub record: Record,
    pub end: End,
}

/// sb's bound on the lines whose logouts the walk keeps at once
/// (`newest_login`), not `last`'s: a real wtmp has a handful (`pts/N`), and
/// only a crafted one, with many lines and no login, comes near it. Why
/// not an LRU map (the `lru` crate): a new dependency of motd, to forget
/// one line at a time where only a crafted file forgets any.
pub(crate) const LOGOUT_LINES_MAX: usize = 4096;

/// The newest login in `records` (newest first), as `last`'s
/// `process_wtmp_file` finds its first: a shutdown, a boot, or a run level
/// `0` or `6` (`ut_pid & 255`) forgets the logouts seen so far and makes an
/// older login end there, `down` after a shutdown, else `crash`; a logout
/// with a line is kept by it, the last one seen (the earliest after the
/// login) winning. The first login ends at its line's logout, else at
/// that boot, else is open: gone when `phantom` says so, else still
/// logged in. Its `-n 5` window is gone (motd spec): five newer boots
/// don't hide a login.
pub(crate) fn newest_login(
    records: impl IntoIterator<Item = Record>,
    phantom: impl Fn(&Record) -> bool,
) -> Option<Login> {
    let mut lastboot = 0;
    let mut whydown: fn(i64) -> End = End::Crash;
    let mut logouts: std::collections::HashMap<Vec<u8>, i64> = std::collections::HashMap::new();
    for record in records {
        let mut kind = record.corrected();
        let mut down = matches!(kind, SHUTDOWN_TIME | BOOT_TIME);
        match kind {
            RUN_LVL => {
                let level = record.pid & 255;
                if level == u32::from(b'0') || level == u32::from(b'6') {
                    down = true;
                    kind = SHUTDOWN_TIME;
                }
            }
            USER_PROCESS => {
                let end = if let Some(&at) = logouts.get(&record.line) {
                    End::Logout(at)
                } else if lastboot != 0 {
                    whydown(lastboot)
                } else if phantom(&record) {
                    End::Gone
                } else {
                    End::StillLoggedIn
                };
                return Some(Login { record, end });
            }
            DEAD_PROCESS if !record.line.is_empty() => {
                // Past the bound the logouts kept so far, the newest, are
                // forgotten: those nearest the login come last.
                if logouts.len() >= LOGOUT_LINES_MAX && !logouts.contains_key(&record.line) {
                    logouts.clear();
                }
                logouts.insert(record.line.clone(), record.time);
            }
            _ => {}
        }
        if down {
            lastboot = record.time;
            whydown = if kind == SHUTDOWN_TIME {
                End::Down
            } else {
                End::Crash
            };
            logouts.clear();
        }
    }
    None
}

/// What [`is_phantom`] reads of the host, so the tests can invent it.
#[derive(Debug, Clone)]
pub(crate) struct Host {
    /// This boot's start, in seconds since the epoch.
    pub boot: i64,
    /// `/proc` (`<pid>/loginuid`).
    pub proc: PathBuf,
    /// `/dev` (`<ut_line>`).
    pub dev: PathBuf,
    /// The user database's uid for a name (`getpwnam`).
    pub uid_of: fn(&str) -> Option<u32>,
}

impl Host {
    /// This host: its boot from `CLOCK_BOOTTIME` as `last`'s
    /// `get_boot_time` (util-linux `lib/monotonic.c`, rustix's
    /// `clock_gettime`,
    /// <https://docs.rs/rustix/1.1.6/rustix/time/fn.clock_gettime.html>),
    /// its `/proc` and `/dev`, and glibc's `getpwnam_r` through nix
    /// (<https://docs.rs/nix/0.31.3/nix/unistd/struct.User.html#method.from_name>).
    pub fn here() -> Self {
        let up = rustix::time::clock_gettime(rustix::time::ClockId::Boottime).tv_sec;
        Self {
            boot: jiff::Timestamp::now().as_second() - up,
            proc: PathBuf::from("/proc"),
            dev: PathBuf::from("/dev"),
            uid_of: |name| {
                nix::unistd::User::from_name(name)
                    .ok()
                    .flatten()
                    .map(|user| user.uid.as_raw())
            },
        }
    }
}

/// `last`'s `is_phantom`: whether a login with no end recorded is gone. It
/// is when it began before this boot, when its user isn't known, when
/// `/proc/<pid>/loginuid` holds another uid or no number (procfs's
/// `Process::loginuid`,
/// <https://docs.rs/procfs/0.18.0/procfs/process/struct.Process.html#method.loginuid>),
/// or, without that process or file, when `/dev/<line>` is missing or
/// owned by another uid. A line that isn't a relative path of plain parts
/// (`/etc/x`, `../x`) is gone too: `last` joins it to `/dev/` as text,
/// where it could name any file, which sb doesn't stat.
pub(crate) fn is_phantom(record: &Record, host: &Host) -> bool {
    if record.time < host.boot {
        return true;
    }
    // getpwnam takes a C string; a name that isn't UTF-8 names no user nix
    // can look up.
    let Some(uid) = std::str::from_utf8(&record.user).ok().and_then(host.uid_of) else {
        return true;
    };
    let process = procfs::process::Process::new_with_root(host.proc.join(record.pid.to_string()));
    match process.and_then(|process| process.loginuid()) {
        Ok(found) => return found != uid,
        Err(procfs::ProcError::NotFound(_)) => {}
        Err(_) => return true,
    }
    let line = Path::new(std::ffi::OsStr::from_bytes(&record.line));
    if line.as_os_str().is_empty()
        || !line
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return true;
    }
    match std::fs::metadata(host.dev.join(line)) {
        Ok(meta) => meta.uid() != uid,
        Err(_) => true,
    }
}

/// The file's whole records, newest first. Opened without following a
/// link, without blocking and without taking a terminal (`O_NOFOLLOW |
/// O_NONBLOCK | O_NOCTTY | O_CLOEXEC`, rustix's `open`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>), and only a
/// regular file with one link is read: `/var/log` is `root:syslog 0775` on
/// Ubuntu, so a FIFO, a symbolic link or a hard link to another file there
/// must neither hang nor redirect the read. Its owner isn't checked:
/// `last` checks none, and a writer of `/var/log` can write wtmp's records
/// anyway. Records are aligned to the file's start, as glibc's reader reads
/// them; a partial last record is left out.
///
/// # Errors
///
/// The file can't be opened, isn't a regular file, or its length can't be
/// read.
pub(crate) fn open(path: &Path) -> io::Result<Records> {
    use rustix::fs::{Mode, OFlags};
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if meta.nlink() != 1 {
        return Err(io::Error::other("a file with other links"));
    }
    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    Ok(Records {
        file,
        left: size / RECORD,
        chunk: Vec::new(),
        at: 0,
    })
}

/// How many records one read takes.
const CHUNK: usize = 64;

/// The records of [`open`], newest first, read back a chunk at a time
/// (`pread`, std's `FileExt::read_exact_at`); a read that fails ends them,
/// logged.
#[derive(Debug)]
pub(crate) struct Records {
    file: File,
    /// Records not yet read, before the chunk.
    left: usize,
    chunk: Vec<u8>,
    /// Bytes of the chunk not yet given, from its start.
    at: usize,
}

impl Iterator for Records {
    type Item = Record;

    fn next(&mut self) -> Option<Record> {
        if self.at == 0 {
            if self.left == 0 {
                return None;
            }
            let count = self.left.min(CHUNK);
            self.left -= count;
            self.chunk.resize(count * RECORD, 0);
            let offset = u64::try_from(self.left * RECORD).unwrap_or(u64::MAX);
            if let Err(err) = self.file.read_exact_at(&mut self.chunk, offset) {
                tracing::warn!(error = %err, "wtmp not read");
                self.left = 0;
                return None;
            }
            self.at = self.chunk.len();
        }
        self.at -= RECORD;
        Some(Record::decode(&self.chunk[self.at..self.at + RECORD]))
    }
}

/// wtmp records built for tests, in this architecture's layout.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    /// One record: its type, pid, line, user, host and time, the rest
    /// zero, as glibc's `updwtmp` and systemd's `utmp-wtmp.c` write them
    /// from a zeroed `struct utmp`.
    ///
    /// # Panics
    ///
    /// When a text is longer than its field, or the time doesn't fit the
    /// layout.
    #[must_use]
    pub fn record(
        kind: i16,
        pid: i32,
        line: &[u8],
        user: &[u8],
        host: &[u8],
        time: i64,
    ) -> Vec<u8> {
        let mut record = vec![0; super::RECORD];
        record[0..2].copy_from_slice(&kind.to_ne_bytes());
        record[super::PID..super::PID + 4].copy_from_slice(&pid.to_ne_bytes());
        for (range, text) in [
            (super::LINE, line),
            (super::USER, user),
            (super::HOST, host),
        ] {
            assert!(
                text.len() <= range.len(),
                "{text:?} is longer than its field"
            );
            record[range.start..range.start + text.len()].copy_from_slice(text);
        }
        super::layout::set_time(&mut record, time);
        record
    }

    /// A login (`USER_PROCESS`), as sshd writes it.
    #[must_use]
    pub fn login(pid: i32, line: &str, user: &str, host: &str, time: i64) -> Vec<u8> {
        record(
            7,
            pid,
            line.as_bytes(),
            user.as_bytes(),
            host.as_bytes(),
            time,
        )
    }

    /// A logout (`DEAD_PROCESS`, no user), as glibc's `logwtmp(line, "",
    /// "")`.
    #[must_use]
    pub fn logout(pid: i32, line: &str, time: i64) -> Vec<u8> {
        record(8, pid, line.as_bytes(), b"", b"", time)
    }
}
