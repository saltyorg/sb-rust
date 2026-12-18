//! A missing config file copied in from Saltbox's default (config spec,
//! Behaviour, "A missing file Saltbox ships a default for"; decisions 10
//! and 11): Saltbox's playbook reads `defaults/<file>.default` in the
//! file's place (saltbox.yml's `vars_files`), and sb makes the file the
//! user edits. Only a file that doesn't exist: an existing one, whatever
//! it holds, is never replaced.
//!
//! Library-backed: every file step goes through rustix on handles opened
//! without following links, as motd.yml's migration does (`openat2`,
//! `openat`, `statat`, `linkat`, `unlinkat`, `fsync`;
//! <https://docs.rs/rustix/1.1.6/rustix/fs/fn.linkat.html>), and std's
//! `fchown` and `File::set_permissions` on the new file's handle
//! (<https://doc.rust-lang.org/std/os/unix/fs/fn.fchown.html>); a root
//! that can't be opened that way has its files looked at by path with
//! std's `fs::symlink_metadata` (`lstat`), never written. Why not
//! ops' `copy_default_configs` (sb setup's copy): it lives in sb-ops,
//! which sb-config can't depend on (the capability map), writes in place
//! by path and keeps root as the owner; this copy keeps the default's
//! owner. Why `linkat` over a rename with `RENAME_NOREPLACE`: both never
//! replace a file, and `linkat` works on every local filesystem, where
//! `renameat2`'s flag doesn't (ZFS before 2.2). Why not tempfile's
//! `persist_noclobber`: it works by path, where root must stay on the
//! folder's handle (the Saltbox user owns the checkout).

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use sb_cli_core::config::MAX_FILE_BYTES;

use crate::migrate::open_folder;
use crate::run::File;

/// How the default is opened: read-only, never blocking (a FIFO can't
/// hang sb), not kept across an exec, never made the controlling
/// terminal. A link isn't followed anywhere on its path, the last part
/// included ([`READ_RESOLVE`]'s `NO_SYMLINKS`). Constants, as
/// `facts::session`'s flags.
pub(crate) const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOCTTY);

/// How the default's path is resolved under the root: no link, no mount
/// point crossed (a FUSE mount there could hang root's run, cli-core's
/// `read_beneath` rule), never above the root.
const READ_RESOLVE: ResolveFlags = ResolveFlags::NO_SYMLINKS
    .union(ResolveFlags::NO_XDEV)
    .union(ResolveFlags::BENEATH);

/// How the temporary file is made: new (`O_EXCL`, so never through a
/// link), write-only, not kept across an exec.
const CREATE_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// How the copy of a file's default went.
#[derive(Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    /// Nothing to do: the file has no default entry, something is at its
    /// path (a link included), or the root isn't there (the file's check
    /// reports it).
    NotNeeded,
    /// The default was copied in.
    Copied,
    /// There is no default to copy (the missing file stays its issue).
    NoDefault,
    /// The copy failed, for this reason; nothing is left behind.
    Failed(String),
}

/// The Saltbox root as the default copies open it ([`open_folder`]: no
/// link anywhere on its path), opened at most once, by the first copy
/// that needs it: one root for a run's files, so each file's look costs
/// its `statat` alone, where opening the root for each file cost an
/// `openat2`, a `statat` and a `close` a file on every run (performance
/// round 5). The outcome of that open is every file's; when it fails,
/// each file is looked at by its path instead ([`copy_default_in`]), and
/// only a missing one is refused.
#[derive(Debug)]
pub struct Root<'a> {
    path: &'a Path,
    opened: std::sync::OnceLock<rustix::io::Result<OwnedFd>>,
}

impl<'a> Root<'a> {
    /// The root at `path`, not opened yet.
    #[must_use]
    pub fn new(path: &'a Path) -> Self {
        Self {
            path,
            opened: std::sync::OnceLock::new(),
        }
    }

    fn opened(&self) -> &rustix::io::Result<OwnedFd> {
        self.opened.get_or_init(|| open_folder(self.path))
    }
}

/// [`copy_default_in`] with the root at `root` opened for this file alone.
#[must_use]
pub fn copy_default(root: &Path, file: File) -> CopyOutcome {
    copy_default_in(&Root::new(root), file)
}

/// `file`'s default copied to its path under `root` when nothing is
/// there: the default's bytes (a regular file, read up to cli-core's
/// 1 MiB through a handle that follows no link), written to a new
/// temporary file beside the file, given the default's owner and group
/// and mode 0600, synced, then linked to the file's name, which never
/// replaces anything; the temporary name removed and the folder synced.
/// A file that appears meanwhile is kept ([`CopyOutcome::NotNeeded`]).
/// A root reached through a link, or one that can't be opened at all,
/// isn't written in (motd.yml's migration's rule): a missing file's copy
/// fails, saying why; a file that is there, or whose path can't be
/// looked at (its check reports it), needs none, as under a root that
/// opens. Logged.
#[must_use]
pub fn copy_default_in(root: &Root<'_>, file: File) -> CopyOutcome {
    let Some(default) = file.default else {
        return CopyOutcome::NotNeeded;
    };
    // In a build for tests, never the host's checkout (as motd.yml's
    // migration: a mutant dropping `SB_SALTBOX_DIR` points there).
    if cfg!(any(test, feature = "testing")) && root.path.starts_with("/srv") {
        return CopyOutcome::Failed("a test build doesn't write under /srv".to_string());
    }
    let dir = match root.opened() {
        Ok(dir) => dir,
        Err(Errno::NOENT) => return CopyOutcome::NotNeeded,
        // A root reached through a link, or one that can't be opened at
        // all: only a missing file is refused (the maintainer,
        // 2026-11-22). Anything else at its path, or an error looking
        // (the file's check reports it), needs no copy and no warning, as
        // `statat` decides below. The path is only looked at (`lstat`),
        // never written through.
        Err(_)
            if !matches!(
                fs::symlink_metadata(root.path.join(file.path)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound
            ) =>
        {
            return CopyOutcome::NotNeeded;
        }
        Err(errno) => {
            let why = format!(
                "the Saltbox root can't be opened without following a link: {}",
                std::io::Error::from(*errno)
            );
            tracing::warn!(file = file.path, default, error = %why, "missing config file not copied from Saltbox's default");
            return CopyOutcome::Failed(why);
        }
    };
    match rustix::fs::statat(dir, file.path, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {}
        _ => return CopyOutcome::NotNeeded,
    }
    let copy = match read_default(dir, default) {
        Ok(Some(found)) => match write_new(dir, file.path, &found.bytes, found.owner) {
            Ok(true) => CopyOutcome::Copied,
            Ok(false) => CopyOutcome::NotNeeded,
            Err(err) => CopyOutcome::Failed(err.to_string()),
        },
        Ok(None) => CopyOutcome::NoDefault,
        Err(err) => CopyOutcome::Failed(err.to_string()),
    };
    match &copy {
        CopyOutcome::Copied => {
            tracing::info!(
                file = file.path,
                default,
                "missing config file copied from Saltbox's default"
            );
        }
        CopyOutcome::Failed(error) => tracing::warn!(
            file = file.path,
            default,
            error = %error,
            "missing config file not copied from Saltbox's default"
        ),
        CopyOutcome::NoDefault => tracing::info!(
            file = file.path,
            default,
            "missing config file has no default to copy"
        ),
        CopyOutcome::NotNeeded => {}
    }
    copy
}

/// A default's bytes and its owner and group.
struct Default {
    bytes: Vec<u8>,
    owner: (u32, u32),
}

/// The default at `default` under `dir`, none when it isn't there.
/// Opened with no link on its path, no mount point crossed (a FUSE mount
/// there could hang root's run, cli-core's `read_beneath` rule) and
/// without blocking (a FIFO can't hang sb), checked to be a regular
/// file with no other hard link, read up to cli-core's cap.
fn read_default(dir: &OwnedFd, default: &str) -> std::io::Result<Option<Default>> {
    let fd = match rustix::fs::openat2(dir, default, READ_FLAGS, Mode::empty(), READ_RESOLVE) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(errno.into()),
    };
    let stat = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(std::io::Error::other(format!(
            "{default} is not a regular file"
        )));
    }
    // A second link is a file linked in from elsewhere, not Saltbox's
    // default: refused, as sb-ops's restore and the motd migration
    // refuse one.
    if stat.st_nlink != 1 {
        return Err(std::io::Error::other(format!(
            "{default} has other hard links"
        )));
    }
    let mut bytes = Vec::new();
    let cap = u64::try_from(MAX_FILE_BYTES).unwrap_or(u64::MAX);
    fs::File::from(fd)
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::other(format!(
            "{default} is larger than {MAX_FILE_BYTES} bytes"
        )));
    }
    Ok(Some(Default {
        bytes,
        owner: (stat.st_uid, stat.st_gid),
    }))
}

/// `bytes` written as a new file `name` in `dir`, owned by `owner`, mode
/// 0600: `false` when a file appeared at `name` meanwhile (kept as it
/// is). The temporary file is removed on every path but a crash between
/// its creation and its removal (it then holds the default's bytes,
/// 0600). A folder sync that fails after the link is logged: the file
/// is in place.
fn write_new(dir: &OwnedFd, name: &str, bytes: &[u8], owner: (u32, u32)) -> std::io::Result<bool> {
    let temporary = format!(
        ".{name}.{}.{:016x}.sb-tmp",
        std::process::id(),
        fastrand::u64(..)
    );
    let fd = rustix::fs::openat(
        dir,
        temporary.as_str(),
        CREATE_FLAGS,
        Mode::from_raw_mode(0o600),
    )?;
    let mut file = fs::File::from(fd);
    let written = file
        .write_all(bytes)
        .and_then(|()| std::os::unix::fs::fchown(&file, Some(owner.0), Some(owner.1)))
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(0o600)))
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            match rustix::fs::linkat(dir, temporary.as_str(), dir, name, AtFlags::empty()) {
                Ok(()) => Ok(true),
                Err(Errno::EXIST) => Ok(false),
                Err(errno) => Err(errno.into()),
            }
        });
    drop(file);
    let _ = rustix::fs::unlinkat(dir, temporary.as_str(), AtFlags::empty());
    let linked = written?;
    if linked && let Err(errno) = rustix::fs::fsync(dir) {
        tracing::warn!(error = %std::io::Error::from(errno), "Saltbox root not synced after the default copy");
    }
    Ok(linked)
}

#[cfg(test)]
mod tests;
