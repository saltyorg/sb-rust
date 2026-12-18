//! `sb update`'s comparison records (ops spec, "What moved, and the
//! closing hint", and decision 54): before a checkout's git phase can
//! move it, the commit it was on is recorded under sb's state directory
//! (`/var/lib/sb`), so a run that ends before the announcements are
//! compared leaves the next update the commit to compare from. The
//! record is cleared once a comparison has returned and its migrations
//! question was answered, but for one kept when its check in git was
//! stopped (cancelled, or past repo's read limit), git couldn't be run,
//! or HEAD couldn't be read: what it holds wasn't compared, so it stays
//! for the next update.
//!
//! One file per checkout, `announcements-since-<repo>`, holding the
//! commit's full id and a newline, 0644 and root's, written whole or not
//! at all: a temporary file in the directory, synced, renamed over the
//! record (tempfile's `persist`,
//! <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html#method.persist>),
//! then the directory synced, so the rename survives a crash
//! (<https://doc.rust-lang.org/std/fs/struct.File.html#method.sync_all>),
//! as release's `activate`.

use std::fs::{DirBuilder, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use sb_cli_core::config::read_small;

use crate::Checkout;

/// `checkout`'s record in sb's state directory `state`.
pub(crate) fn path(state: &Path, checkout: Checkout) -> PathBuf {
    state.join(format!("announcements-since-{}", checkout.repo_flag()))
}

/// The commit the record at `path` holds, `None` when there is none.
///
/// # Errors
///
/// The record can't be read (cli-core's `read_small`), or doesn't hold
/// one full commit id (40 or 64 lowercase hex digits).
pub(crate) fn read(path: &Path) -> Result<Option<String>, String> {
    let Some(text) = read_small(path).map_err(|err| err.to_string())? else {
        return Ok(None);
    };
    let commit = text.trim_end_matches('\n');
    let hex = commit
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if hex && matches!(commit.len(), 40 | 64) {
        Ok(Some(commit.to_owned()))
    } else {
        Err("not a commit id".to_owned())
    }
}

/// `commit` recorded at `path`, its directory made (0755) when missing.
///
/// # Errors
///
/// The directory, the temporary file, its write, sync or rename, or the
/// directory's sync.
pub(crate) fn write(path: &Path, commit: &str) -> io::Result<()> {
    let dir = directory(path);
    DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(".announcements-since-")
        .tempfile_in(dir)?;
    // Set on the open file, not through tempfile's `Builder::permissions`,
    // whose mode the umask masks (tempfile 3.27.0's docs).
    file.as_file()
        .set_permissions(Permissions::from_mode(0o644))?;
    file.write_all(format!("{commit}\n").as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|err| err.error)?;
    File::open(dir).and_then(|dir| dir.sync_all())
}

/// The record at `path` removed, and its directory synced; nothing when
/// there is none.
///
/// # Errors
///
/// The removal, but for a record that isn't there ([`ClearError::Remove`]),
/// or the directory's sync after it ([`ClearError::Sync`]).
pub(crate) fn clear(path: &Path) -> Result<(), ClearError> {
    match std::fs::remove_file(path) {
        Ok(()) => File::open(directory(path))
            .and_then(|dir| dir.sync_all())
            .map_err(ClearError::Sync),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(ClearError::Remove(err)),
    }
}

/// Why [`clear`] failed.
#[derive(Debug)]
pub(crate) enum ClearError {
    /// The record couldn't be removed.
    Remove(io::Error),
    /// The record was removed, but its directory's sync then failed.
    Sync(io::Error),
}

/// What a record that can't be removed leads to, in most places.
const AGAIN: &str = "the next update compares since it again";

/// `checkout`'s record at `path` removed ([`clear`]), the run log told;
/// when it can't be, the warning to show, naming it (the next update
/// compares since it again).
pub(crate) fn removed(checkout: Checkout, path: &Path) -> Option<String> {
    removed_then(checkout, path, AGAIN)
}

/// [`removed`], its warning ending with `then`, what follows from the
/// record left; a directory in the record's place gets its own ending,
/// since no update can read or write it.
pub(crate) fn removed_then(checkout: Checkout, path: &Path, then: &str) -> Option<String> {
    let name = checkout.name();
    match clear(path) {
        Ok(()) => {
            tracing::info!(repo = name, "comparison record cleared");
            None
        }
        Err(err) => Some(not_cleared(checkout, path, &err, then)),
    }
}

/// The warning for `checkout`'s record at `path` that [`clear`] failed
/// with `err`, the run log told: a failed sync after the removal says
/// so; a record not removed ends with `then`, or, a directory in its
/// place, with how to fix that.
fn not_cleared(checkout: Checkout, path: &Path, err: &ClearError, then: &str) -> String {
    let (name, file) = (checkout.name(), path.display());
    match err {
        ClearError::Sync(err) => {
            tracing::warn!(repo = name, file = %file, error = %err, "comparison record cleared, directory not synced");
            format!(
                "{name}: comparison record {file} removed, but its directory's sync failed ({err})"
            )
        }
        ClearError::Remove(err) => {
            tracing::warn!(repo = name, file = %file, error = %err, "comparison record not cleared");
            let directory = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
            let then = if directory {
                "it is a directory, which no update can read or write: remove it"
            } else {
                then
            };
            format!("{name}: comparison record {file} not removed ({err}); {then}")
        }
    }
}

/// `path`'s directory, `.` for a bare file name.
fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests;
