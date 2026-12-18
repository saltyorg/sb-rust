//! The run lock (spec, "Run lock"; the maintainer, 2026-11-18): the
//! commands that change the host run one at a time, under an exclusive
//! `flock` on [`FILE`] in [`DIR`], which the kernel releases when the
//! holder ends, however it ends.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, FileExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use tokio_util::sync::CancellationToken;

/// The lock's directory: in `/run`, a root-owned 0755 tmpfs, so only root
/// can make it (spec: why not `/var/lock`, which is world-writable).
pub const DIR: &str = "/run/sb";

/// The lock file in [`DIR`].
pub const FILE: &str = "run.lock";

/// The variable naming the lock's directory in sb's test builds (the
/// `testing` feature, never a release build), so tests never use the
/// host's.
#[cfg(feature = "testing")]
pub const DIR_VAR: &str = "SB_TEST_RUN_LOCK_DIR";

/// How often a waiting sb tries again (std's `File::try_lock`,
/// `flock(LOCK_EX | LOCK_NB)`,
/// <https://doc.rust-lang.org/1.100.0/std/fs/struct.File.html#method.try_lock>),
/// and checks for Ctrl-C or a signal. Why not the blocking `File::lock`:
/// a `flock` that waits can't be cancelled. signal-hook installs its
/// handlers with `SA_RESTART`, which restarts the call, and they run on
/// sb's signals thread, not the one waiting, so Ctrl-C couldn't end the
/// wait.
const POLL: Duration = Duration::from_millis(100);

/// The most of the holder's record a waiting sb reads.
const RECORD_LIMIT: usize = 256;

/// Saltbox's backup lock, in its checkout (spec, "Run lock", Saltbox's
/// backup): Saltbox's `backup` and `backup2` roles touch
/// `<checkout>/backup.lock` once their sanity check has passed and remove
/// it when they end, however they end. It holds no pid and no `flock`, so
/// it says nothing of its own liveness: a backup killed outright leaves it.
const BACKUP_LOCK: &str = "backup.lock";

/// The playbook Saltbox's scheduled backup runs, in its checkout: cron's
/// `sudo ... ansible-playbook <checkout>/backup.yml --tags backup2` (or
/// `backup`; `roles/backup2/tasks/cron.yml`), as root.
const BACKUP_PLAYBOOK: &str = "backup.yml";

/// When the backup holding the lock in `checkout` started, as the lock's
/// mtime says, and its playbook's pid, while it runs: the lock is there
/// (looked at without following a link, as Ansible's `stat` does by
/// default) and `alive` gives the pid of a process running the backup's
/// playbook ([`BackupPlaybook`]). Liveness, not the lock's age, decides
/// (the maintainer, 2026-11-18): a lock left by a dead backup holds
/// nothing however young, and a backup past Saltbox's own age limits
/// still holds while it runs. sb never writes the file.
fn backup_running(
    checkout: &Path,
    alive: impl FnOnce() -> Option<i32>,
) -> Option<(SystemTime, i32)> {
    let since = std::fs::symlink_metadata(checkout.join(BACKUP_LOCK))
        .ok()?
        .modified()
        .ok()?;
    alive().map(|pid| (since, pid))
}

/// The process running Saltbox's backup playbook from a checkout, found
/// once and then held: procfs's `Process` keeps `/proc/<pid>` open, so a
/// later poll asks only it (`is_alive`, one `stat` read) and a pid reused
/// by another process can't pass for it; `/proc` is scanned again only once
/// it is gone (every process's `cmdline`, `status` and namespaces: procfs's
/// `all_processes`,
/// <https://docs.rs/procfs/0.18.0/procfs/process/fn.all_processes.html>).
struct BackupPlaybook<'a> {
    checkout: &'a Path,
    held: Option<procfs::process::Process>,
}

impl BackupPlaybook<'_> {
    /// The live backup playbook's pid, if one runs.
    fn alive(&mut self) -> Option<i32> {
        if let Some(process) = &self.held
            && process.is_alive()
        {
            return Some(process.pid());
        }
        self.held = find_backup_playbook(self.checkout);
        self.held.as_ref().map(procfs::process::Process::pid)
    }
}

/// A process on the host running Saltbox's backup playbook from
/// `checkout` ([`runs_backup_playbook`]), as root (its effective uid, from
/// `status`; the backup only runs so) and in sb's own mount namespace (not
/// a container's): any user or container can name its own process after
/// the playbook. A process that ends or can't be read meanwhile is
/// skipped; a `/proc` that can't be listed finds none, logged.
fn find_backup_playbook(checkout: &Path) -> Option<procfs::process::Process> {
    let processes = match procfs::process::all_processes() {
        Ok(processes) => processes,
        Err(err) => {
            tracing::warn!(error = %err, "can't list processes to look for a Saltbox backup");
            return None;
        }
    };
    let own_mount = mount_namespace(&procfs::process::Process::myself().ok()?)?;
    processes.flatten().find(|process| {
        process
            .cmdline()
            .is_ok_and(|args| runs_backup_playbook(&args, || process.cwd().ok(), checkout))
            && process.status().is_ok_and(|status| status.euid == 0)
            && mount_namespace(process) == Some(own_mount)
    })
}

/// `process`'s mount namespace's identifier (procfs's `namespaces`).
fn mount_namespace(process: &procfs::process::Process) -> Option<u64> {
    let namespaces = process.namespaces().ok()?;
    namespaces
        .0
        .get(std::ffi::OsStr::new("mnt"))
        .map(|namespace| namespace.identifier)
}

/// Whether `args` (a process's command line) run Saltbox's backup
/// playbook from `checkout`: the program is `ansible-playbook`, or a
/// Python running it as its script (the venv's entry point, the process
/// that runs the whole playbook); and one argument is
/// `<checkout>/backup.yml`, or a relative path to it from the process's
/// working directory (`cwd`, asked only then; `backup.yml`,
/// `./backup.yml`).
fn runs_backup_playbook(
    args: &[String],
    cwd: impl FnOnce() -> Option<PathBuf>,
    checkout: &Path,
) -> bool {
    let named = |arg: Option<&String>, name: &str| {
        arg.and_then(|arg| Path::new(arg).file_name())
            .and_then(|file| file.to_str())
            .is_some_and(|file| file == name || (name == "python" && file.starts_with("python")))
    };
    let ansible = named(args.first(), "ansible-playbook")
        || (named(args.first(), "python") && named(args.get(1), "ansible-playbook"));
    if !ansible {
        return false;
    }
    let whole = checkout.join(BACKUP_PLAYBOOK);
    if args.iter().any(|arg| Path::new(arg) == whole) {
        return true;
    }
    let relative: Vec<&Path> = args
        .iter()
        .map(Path::new)
        .filter(|arg| arg.is_relative() && arg.file_name() == Some(BACKUP_PLAYBOOK.as_ref()))
        .collect();
    !relative.is_empty()
        && cwd().is_some_and(|dir| relative.iter().any(|arg| dir.join(arg) == whole))
}

/// A wait for Saltbox's backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupWait {
    /// When the backup started: its lock's mtime.
    pub since: SystemTime,
    /// How long sb waited.
    pub waited: Duration,
    /// The pid of the backup's playbook when sb first saw it.
    pub pid: i32,
}

/// Wait while Saltbox's backup runs from `checkout`: its lock there and
/// its playbook alive ([`BackupPlaybook`]). `waiting` is called once, with
/// when it started; every [`POLL`] it is looked at again until the lock is
/// gone or no backup playbook runs, or `token` is cancelled. `None` when no
/// backup ran. Why polled, not an inotify watch or a pidfd: the token is
/// polled anyway, and neither wait is in the tree.
///
/// # Errors
///
/// [`LockError::Interrupted`] once `token` is cancelled while waiting.
pub fn wait_for_backup(
    checkout: &Path,
    token: &CancellationToken,
    waiting: impl FnMut(SystemTime),
) -> Result<Option<BackupWait>, LockError> {
    let mut playbook = BackupPlaybook {
        checkout,
        held: None,
    };
    wait_for_backup_with(checkout, token, waiting, || playbook.alive())
}

/// [`wait_for_backup`] with the liveness check `alive` (M-MOCKABLE-SYSCALLS:
/// the unit tests give theirs).
fn wait_for_backup_with(
    checkout: &Path,
    token: &CancellationToken,
    mut waiting: impl FnMut(SystemTime),
    mut alive: impl FnMut() -> Option<i32>,
) -> Result<Option<BackupWait>, LockError> {
    let started = Instant::now();
    let mut seen = None;
    while let Some((since, pid)) = backup_running(checkout, &mut alive) {
        if seen.is_none() {
            waiting(since);
            seen = Some((since, pid));
        }
        if token.is_cancelled() {
            return Err(LockError::Interrupted);
        }
        std::thread::sleep(POLL);
        if token.is_cancelled() {
            return Err(LockError::Interrupted);
        }
    }
    Ok(seen.map(|(since, pid)| BackupWait {
        since,
        waited: started.elapsed(),
        pid,
    }))
}

/// The line a sb waiting for Saltbox's backup prints once on stderr
/// (spec, "Run lock"), `since` the backup's start as sb shows a time.
#[must_use]
pub fn backup_waiting_line(since: &str) -> String {
    format!("a Saltbox backup is running (since {since}); waiting… (Ctrl-C to give up)")
}

/// The lock's directory: [`DIR`], or a test build's [`DIR_VAR`] when set
/// and not empty.
#[must_use]
pub fn dir() -> PathBuf {
    #[cfg(feature = "testing")]
    if let Some(dir) = std::env::var_os(DIR_VAR).filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    PathBuf::from(DIR)
}

/// The sb holding the lock, as its record says. The record is sb's own:
/// no pidfile crate stores the command (fslock's `try_lock_with_pid`
/// writes the pid alone, besides a lock of its own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    /// `sb <command>`.
    pub command: String,
}

impl Holder {
    /// The record: the pid and the command, a line each.
    fn record(&self) -> String {
        format!("{}\n{}\n", self.pid, self.command)
    }

    /// The holder a record names, or none when it can't be read as one
    /// (being written, or not sb's).
    fn parse(record: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(record).ok()?;
        let mut lines = text.lines();
        let pid = lines.next()?.parse().ok()?;
        let command = lines.next().filter(|command| !command.is_empty())?;
        Some(Self {
            pid,
            command: command.to_owned(),
        })
    }
}

/// The line a waiting sb prints once on stderr (spec, "Waiting"), before
/// [`crate::exit::escaped`]: the holder's record is root's, but printed
/// text from a file is escaped all the same.
#[must_use]
pub fn waiting_line(holder: Option<&Holder>) -> String {
    match holder {
        Some(Holder { pid, command }) => format!(
            "another sb command is running ({command}, pid {pid}); waiting… (Ctrl-C to give up)"
        ),
        None => "another sb command is running; waiting… (Ctrl-C to give up)".to_owned(),
    }
}

/// How this run has the lock.
#[derive(Debug)]
pub enum Taken {
    /// Its own, until this is dropped (the file closed).
    Held {
        file: File,
        /// How long it waited.
        waited: Duration,
        /// The holder it waited for, when it waited and could read one.
        waited_for: Option<Holder>,
    },
    /// An ancestor's: this sb runs under its lock (spec, "Nesting").
    Nested(Holder),
}

/// Why the lock wasn't taken.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("run lock directory {}: {source}", path.display())]
    Dir { path: PathBuf, source: io::Error },
    #[error(
        "run lock directory {} must be a directory owned by the user running sb, not group- or world-writable",
        path.display()
    )]
    UnsafeDir { path: PathBuf },
    #[error("run lock {}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
    #[error("run lock {} must be a regular file owned by the user running sb", path.display())]
    UnsafeFile { path: PathBuf },
    /// Ctrl-C or a signal while waiting, for the run lock or Saltbox's
    /// backup: the run ends by it.
    #[error("interrupted while waiting")]
    Interrupted,
}

/// Take the lock in `dir` for `command` (`sb <command>`), waiting while
/// another sb holds it: `waiting` is called once, with the holder when its
/// record can be read, and every [`POLL`] the lock is tried again until
/// `token` is cancelled. An ancestor's lock is this run's
/// ([`Taken::Nested`]).
///
/// # Errors
///
/// [`LockError`]: the directory or file can't be made or opened, or isn't
/// safe; [`LockError::Interrupted`] once `token` is cancelled.
pub fn take(
    dir: &Path,
    command: &str,
    token: &CancellationToken,
    mut waiting: impl FnMut(Option<&Holder>),
) -> Result<Taken, LockError> {
    let file = open(dir)?;
    let started = Instant::now();
    let mut ancestors = None;
    let mut waited_for = None;
    let mut told = false;
    loop {
        match file.try_lock() {
            Ok(()) => {
                let own = Holder {
                    pid: std::process::id(),
                    command: command.to_owned(),
                };
                write_record(&file, &own).map_err(|source| LockError::File {
                    path: dir.join(FILE),
                    source,
                })?;
                return Ok(Taken::Held {
                    file,
                    waited: started.elapsed(),
                    waited_for,
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                let holder = read_record(&file);
                if let Some(holder) = &holder
                    && ancestors
                        .get_or_insert_with(|| ancestor_pids(std::os::unix::process::parent_id()))
                        .contains(&holder.pid)
                {
                    return Ok(Taken::Nested(holder.clone()));
                }
                if !told {
                    waiting(holder.as_ref());
                    told = true;
                    waited_for = holder;
                }
            }
            Err(std::fs::TryLockError::Error(source)) => {
                return Err(LockError::File {
                    path: dir.join(FILE),
                    source,
                });
            }
        }
        if token.is_cancelled() {
            return Err(LockError::Interrupted);
        }
        std::thread::sleep(POLL);
        if token.is_cancelled() {
            return Err(LockError::Interrupted);
        }
    }
}

/// The lock file, `dir` made first (0700) when missing; both checked:
/// `dir` a directory, not a link, owned by the user running sb and not
/// group- or world-writable; the file opened without following a link,
/// made 0600, a regular file of that user's. std opens it `O_CLOEXEC`, so
/// a child sb starts holds it only until its exec: a child forked while
/// the lock is held shares the lock's open file until then, and the lock
/// stays taken that long after sb lets it go (the inheritance
/// [`crate::fork_lock`] describes). sb holds it for the whole run, so
/// that moment's delay to a waiting sb is all it costs.
fn open(dir: &Path) -> Result<File, LockError> {
    let dir_error = |source| LockError::Dir {
        path: dir.to_owned(),
        source,
    };
    match std::fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            // Not recursive: `/run` is there on a systemd host, and a
            // missing parent isn't sb's to make (tests make theirs).
            match DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(dir_error(err)),
            }
        }
        Err(err) => return Err(dir_error(err)),
    }
    let uid = crate::root::effective_uid();
    let meta = std::fs::symlink_metadata(dir).map_err(dir_error)?;
    if !meta.file_type().is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(LockError::UnsafeDir {
            path: dir.to_owned(),
        });
    }
    let path = dir.join(FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(&path)
        .map_err(|source| LockError::File {
            path: path.clone(),
            source,
        })?;
    let meta = file.metadata().map_err(|source| LockError::File {
        path: path.clone(),
        source,
    })?;
    if !meta.file_type().is_file() || meta.uid() != uid {
        return Err(LockError::UnsafeFile { path });
    }
    Ok(file)
}

/// The file's contents replaced by `holder`'s record: written over the
/// old one first, then cut to its length, so a waiter reading between the
/// two sees the new record's lines first (the rest, the old one's tail, is
/// past the two lines [`Holder::parse`] reads), never a cut one.
fn write_record(file: &File, holder: &Holder) -> io::Result<()> {
    let record = holder.record();
    file.write_all_at(record.as_bytes(), 0)?;
    file.set_len(u64::try_from(record.len()).unwrap_or(u64::MAX))
}

/// The holder the file's record names, read up to [`RECORD_LIMIT`].
fn read_record(file: &File) -> Option<Holder> {
    let mut record = [0; RECORD_LIMIT];
    let read = file.read_at(&mut record, 0).ok()?;
    Holder::parse(&record[..read])
}

/// `pid` and its ancestors, nearest first, from `/proc` (procfs's
/// `Stat::ppid`, <https://docs.rs/procfs/0.18.0/procfs/process/struct.Stat.html#structfield.ppid>):
/// up to init, or as far as `/proc` can be read. At most 4096, so a loop
/// in what `/proc` gives can't hang sb.
fn ancestor_pids(pid: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut next = pid;
    while next > 1 && found.len() < 4096 {
        found.push(next);
        let parent = i32::try_from(next)
            .ok()
            .and_then(|pid| procfs::process::Process::new(pid).ok())
            .and_then(|process| process.stat().ok())
            .and_then(|stat| u32::try_from(stat.ppid).ok());
        match parent {
            Some(parent) => next = parent,
            None => break,
        }
    }
    found
}

#[cfg(test)]
mod tests;
