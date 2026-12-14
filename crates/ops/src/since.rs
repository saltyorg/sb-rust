//! `sb update`'s comparison records (ops spec, "What moved, and the
//! closing hint", and decision 54): before a checkout's git phase can
//! move it, the commit it was on is recorded under sb's state directory
//! (`/var/lib/sb`), so a run that ends before the announcements are
//! compared leaves the next update the commit to compare from. The
//! record is cleared once a comparison has returned and its migrations
//! question was answered.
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
/// The removal, but for a record that isn't there, or the directory's
/// sync.
pub(crate) fn clear(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => File::open(directory(path)).and_then(|dir| dir.sync_all()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// `checkout`'s record at `path` removed ([`clear`]), the run log told;
/// when it can't be, the warning to show, naming it (the next update
/// compares since it again).
pub(crate) fn removed(checkout: Checkout, path: &Path) -> Option<String> {
    let name = checkout.name();
    match clear(path) {
        Ok(()) => {
            tracing::info!(repo = name, "comparison record cleared");
            None
        }
        Err(err) => {
            tracing::warn!(
                repo = name,
                file = %path.display(),
                error = %err,
                "comparison record not cleared"
            );
            Some(format!(
                "{name}: comparison record {} not removed ({err}); the next update compares \
                 since it again",
                path.display()
            ))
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
mod tests {
    use super::*;

    /// An invented commit id.
    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_record_is_written_whole_0644_and_read_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = path(&dir.path().join("var/lib/sb"), Checkout::Sandbox);
        assert_eq!(read(&file), Ok(None));
        write(&file, COMMIT).expect("written");
        assert!(file.ends_with("var/lib/sb/announcements-since-sandbox"));
        assert_eq!(read(&file), Ok(Some(COMMIT.to_owned())));
        let mode = std::fs::metadata(&file)
            .expect("record")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
        let left: Vec<_> = std::fs::read_dir(directory(&file))
            .expect("dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(left, ["announcements-since-sandbox"]);
        clear(&file).expect("cleared");
        assert_eq!(read(&file), Ok(None));
        clear(&file).expect("nothing to clear");
    }

    #[test]
    fn a_record_that_isnt_a_commit_id_is_unreadable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = path(dir.path(), Checkout::Saltbox);
        for text in [
            "",
            "main\n",
            &COMMIT[..39],
            &COMMIT.to_uppercase(),
            &format!("{COMMIT}\n{COMMIT}\n"),
        ] {
            std::fs::write(&file, text).expect("record");
            assert_eq!(read(&file), Err("not a commit id".to_owned()), "{text:?}");
        }
        std::fs::write(&file, "a".repeat(64)).expect("record");
        assert_eq!(read(&file), Ok(Some("a".repeat(64))));
    }
}
