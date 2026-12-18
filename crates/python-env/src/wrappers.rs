//! The venv's command wrappers (python-env spec, steps 12 and 14; sb-go's
//! `python/wrappers.go`): one small shell script per exported command in
//! `/usr/local/bin`, byte for byte sb-go's, so either binary recognises
//! and replaces the other's (decision 7).

use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use tempfile::TempPath;

use crate::Layout;

/// A wrapper's first two lines: what marks it as sb's (or sb-go's).
const HEADER: &str = "#!/bin/sh\n# Managed by sb-go Saltbox venv\n";

/// Why a wrapper couldn't be written or removed, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum WrapperError {
    /// A command name that isn't a venv command's ([`exported`]).
    #[error("unsafe venv command name {0:?}")]
    UnsafeName(String),
    #[error("create wrapper for {}: {cause}", path.display())]
    Create { path: PathBuf, cause: io::Error },
    #[error("write wrapper for {}: {cause}", path.display())]
    Write { path: PathBuf, cause: io::Error },
    #[error("activate wrapper {}: {cause}", path.display())]
    Activate { path: PathBuf, cause: io::Error },
    #[error("remove stale wrapper {}: {cause}", path.display())]
    Remove { path: PathBuf, cause: io::Error },
    #[error("read wrapper {}: {cause}", path.display())]
    Inspect { path: PathBuf, cause: io::Error },
    /// The set failed, and putting it back left wrappers out: `restore`
    /// names each, and where a replaced one's old copy is kept.
    #[error("{failed}; {restore}")]
    NotRestored {
        failed: Box<WrapperError>,
        restore: String,
    },
}

/// Whether `name` is a venv command's (python-env spec, step 10):
/// `ansible*`, `certbot` or `apprise`, every byte an ASCII letter or
/// digit, `.`, `_` or `-`. The wrapper's `exec` line holds the name
/// unquoted, as sb-go's does, so such a name is one shell word with
/// nothing to expand; and only the venv's own commands get a wrapper in
/// a folder that holds other programs (sb, uv). Every command Saltbox's
/// requirements export is one (ansible-core's, ansible-lint's,
/// `ansible-community`, certbot, apprise). Why not quoting the name with
/// shlex's `try_quote`
/// (<https://docs.rs/shlex/2.0.1/shlex/fn.try_quote.html>): it lets `/`
/// and wider punctuation through, and the name is also the wrapper's file
/// name in `/usr/local/bin`; the text also stays sb-go's byte for byte
/// (decision 7).
pub(crate) fn exported(name: &str) -> bool {
    (name.starts_with("ansible") || name == "certbot" || name == "apprise")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// `name`'s wrapper path in `dir`, refusing a name that isn't a venv
/// command's ([`exported`]; sb-go's `wrapperPath` refuses only a name
/// that isn't one plain file name, `filepath.Base(name) != name`, or has
/// a line break).
fn wrapper_path(dir: &Path, name: &str) -> Result<PathBuf, WrapperError> {
    if exported(name) {
        Ok(dir.join(name))
    } else {
        Err(WrapperError::UnsafeName(name.to_string()))
    }
}

/// sb-go's wrapper text for `name` (wrappers.go:75-86), with the layout's
/// active venv (`/srv/ansible/venv` in production).
fn content(layout: &Layout, name: &str) -> String {
    let active = layout.active_venv.display();
    format!(
        "{HEADER}venv_bin=$(/usr/bin/readlink -f {active}/bin) || exit 1\n\
         PATH=\"${{venv_bin}}${{PATH:+:${{PATH}}}}\"\nexport PATH\n\
         exec {active}/bin/{name} \"$@\"\n"
    )
}

/// Write the wrapper of each of `names` into the layout's wrapper
/// directory (sb-go's `installWrappers`), all or none: [`publish`], then
/// the old wrappers' copies dropped ([`Published::commit`]).
///
/// # Errors
///
/// As [`publish`], which leaves every wrapper as it was.
pub fn write_all(layout: &Layout, names: &[String]) -> Result<(), WrapperError> {
    publish(layout, names).map(Published::commit)
}

/// The wrappers of `names` put in place as one set (spec, step 12): each
/// written to a temporary file beside it first (`.sb-wrapper-*`,
/// tempfile's `Builder`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html>), mode
/// 0755 set on the open file (why not `Builder::permissions`: the umask
/// applies to it); then each existing wrapper kept as a hard link beside
/// it (std's `hard_link`, which doesn't follow a link,
/// <https://doc.rust-lang.org/std/fs/fn.hard_link.html>, named by
/// tempfile's `Builder::make_in`); and only then each temporary file
/// renamed over its wrapper (`TempPath::persist`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.persist>).
/// A failure at any point removes the temporary files and puts back the
/// wrappers already renamed (sb-go replaced them one by one, leaving the
/// earlier ones replaced). The returned set keeps the old wrappers' copies
/// until it is committed or rolled back. First, `.sb-wrapper-*` entries
/// a crash left in the folder are removed ([`sweep`]).
///
/// # Errors
///
/// [`WrapperError`]: the first name that's unsafe, a wrapper path that's
/// a directory or can't be looked up, or the first file that can't be
/// written, kept or renamed; [`WrapperError::NotRestored`] around it when
/// a wrapper then couldn't be put back.
pub(crate) fn publish(layout: &Layout, names: &[String]) -> Result<Published, WrapperError> {
    publish_with(layout, names, |temporary, path| {
        temporary.persist(path).map_err(|err| err.error)
    })
}

/// [`publish`] with the final rename given (a test's seam for a rename
/// that fails partway through the set, as `activate_with`'s).
fn publish_with(
    layout: &Layout,
    names: &[String],
    mut rename: impl FnMut(TempPath, &Path) -> io::Result<()>,
) -> Result<Published, WrapperError> {
    sweep(&layout.wrappers);
    let mut written = Vec::with_capacity(names.len());
    for name in names {
        let path = wrapper_path(&layout.wrappers, name)?;
        let text = content(layout, name);
        if sb_cli_core::config::file_matches_nofollow(&path, 0o755, text.as_bytes()) {
            continue;
        }
        let temporary = write_temporary(layout, &text, &path)?;
        written.push((path, temporary));
    }
    let mut kept = Vec::with_capacity(written.len());
    for (path, _) in &written {
        kept.push(keep_old(&layout.wrappers, path)?);
    }
    let mut published = Published {
        replaced: Vec::with_capacity(written.len()),
    };
    let mut failed = None;
    for ((path, temporary), old) in written.into_iter().zip(kept) {
        if let Err(cause) = rename(temporary, &path) {
            failed = Some(WrapperError::Activate { path, cause });
            break;
        }
        published.replaced.push((path, old));
    }
    // The renames made durable: the folder synced once after the set
    // (fsync(2) on the directory), its failure the set's, put back.
    if failed.is_none()
        && !published.replaced.is_empty()
        && let Err(cause) = std::fs::File::open(&layout.wrappers).and_then(|dir| dir.sync_all())
    {
        failed = Some(WrapperError::Activate {
            path: layout.wrappers.clone(),
            cause,
        });
    }
    if let Some(failed) = failed {
        return Err(match published.rollback() {
            Ok(()) => failed,
            Err(restore) => WrapperError::NotRestored {
                failed: Box::new(failed),
                restore,
            },
        });
    }
    Ok(published)
}

/// The `.sb-wrapper-*` entries in `dir` removed, each logged: the
/// temporary files and old wrappers' copies a crash between a set's renames
/// left (sb's own names, from tempfile's `Builder::prefix`). Under
/// cli-core's fork lock, as the writes. A folder that can't be listed is
/// left to the write that follows, whose error names it; an entry that
/// can't be removed is logged and left.
fn sweep(dir: &Path) {
    sb_cli_core::fork_lock::writing(|| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_name().as_bytes().starts_with(b".sb-wrapper-") {
                continue;
            }
            let path = entry.path();
            match std::fs::remove_file(&path) {
                Ok(()) => tracing::info!(path = %path.display(), "removed a leftover wrapper file"),
                Err(err) => {
                    tracing::warn!(%err, path = %path.display(), "could not remove a leftover wrapper file");
                }
            }
        }
    });
}

/// `text` in a new temporary file beside `path`, mode 0755.
fn write_temporary(layout: &Layout, text: &str, path: &Path) -> Result<TempPath, WrapperError> {
    // Opened, written and closed (`into_temp_path` closes it,
    // <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html#method.into_temp_path>)
    // under cli-core's fork lock, so no child sb starts meanwhile holds it
    // open when sb runs ansible-playbook through it (ETXTBSY,
    // `fork_lock`).
    sb_cli_core::fork_lock::writing(|| {
        let mut file = tempfile::Builder::new()
            .prefix(".sb-wrapper-")
            .tempfile_in(&layout.wrappers)
            .map_err(|cause| WrapperError::Create {
                path: path.to_path_buf(),
                cause,
            })?;
        // Synced before it is renamed into place ([`publish_with`] syncs
        // the folder after), so a power loss never leaves an empty
        // wrapper under the name (fsync(2),
        // <https://man7.org/linux/man-pages/man2/fsync.2.html>).
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| {
                file.as_file()
                    .set_permissions(std::fs::Permissions::from_mode(0o755))
            })
            .and_then(|()| file.as_file().sync_all());
        written.map_err(|cause| WrapperError::Write {
            path: path.to_path_buf(),
            cause,
        })?;
        Ok(file.into_temp_path())
    })
}

/// The entry at `path` kept as a hard link beside it, removed when the
/// returned path drops; none when nothing is there. A directory is
/// refused: a wrapper never replaces one.
fn keep_old(dir: &Path, path: &Path) -> Result<Option<TempPath>, WrapperError> {
    let failed = |cause| WrapperError::Activate {
        path: path.to_path_buf(),
        cause,
    };
    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(failed(err)),
        Ok(meta) if meta.is_dir() => {
            return Err(failed(io::Error::from(rustix::io::Errno::ISDIR)));
        }
        Ok(_) => {}
    }
    tempfile::Builder::new()
        .prefix(".sb-wrapper-")
        .make_in(dir, |copy| std::fs::hard_link(path, copy))
        .map(|kept| Some(kept.into_temp_path()))
        .map_err(failed)
}

/// A wrapper set in place, with what each wrapper replaced kept until
/// [`Published::commit`] drops it or [`Published::rollback`] puts it back.
/// Dropped without either, it is committed: each copy is a `TempPath`,
/// removed on drop, only without [`Published::commit`]'s log line for one
/// that can't be.
#[derive(Debug)]
#[must_use = "commit the set or roll it back"]
pub(crate) struct Published {
    /// Each wrapper renamed into place, in order, with the hard link to
    /// the entry it replaced (none where there was none).
    replaced: Vec<(PathBuf, Option<TempPath>)>,
}

impl Published {
    /// Keep the new set: the old wrappers' copies are removed. One that
    /// can't be is left as a `.sb-wrapper-*` file, and the run log names
    /// it.
    pub(crate) fn commit(self) {
        for (_, old) in self.replaced {
            if let Some(old) = old {
                let left = old.to_path_buf();
                if let Err(err) = old.close() {
                    tracing::warn!(%err, path = %left.display(), "could not remove an old wrapper's copy");
                }
            }
        }
    }

    /// Put every wrapper back as it was, latest first: a replaced one
    /// renamed back from its copy, a new one removed. A step that fails
    /// is logged and the rest go on; a replaced wrapper's copy is then
    /// kept (`TempPath::keep`,
    /// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.keep>),
    /// so its old bytes aren't lost.
    ///
    /// # Errors
    ///
    /// What couldn't be put back, each wrapper with its cause and where
    /// its old copy is kept, for the caller's error.
    pub(crate) fn rollback(self) -> Result<(), String> {
        let mut failures = Vec::new();
        for (path, old) in self.replaced.into_iter().rev() {
            let failure = match old {
                Some(old) => old.persist(&path).err().map(|err| {
                    let copy = match err.path.keep() {
                        Ok(copy) => format!("its old copy is kept at {}", copy.display()),
                        Err(kept) => format!("its old copy is lost: {}", kept.error),
                    };
                    format!(
                        "could not put back {}: {}; {copy}",
                        path.display(),
                        err.error
                    )
                }),
                None => std::fs::remove_file(&path).err().map(|err| {
                    format!("could not remove the new wrapper {}: {err}", path.display())
                }),
            };
            if let Some(failure) = failure {
                tracing::warn!(failure, "could not put a wrapper back");
                failures.push(failure);
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
}

/// Whether the file at `path` starts with the exact two-line header
/// (sb-go's `isManagedWrapper`): a missing or shorter file isn't one.
/// Opened as [`publish_with`]'s check opens a wrapper (cli-core's
/// `file_matches_nofollow`): never through a link at `path`
/// (`O_NOFOLLOW`), without blocking on a FIFO (`O_NONBLOCK`) or taking a
/// terminal (`O_NOCTTY`), and only a regular file, checked on the handle
/// (rustix's `open`, <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>).
/// A link isn't one (`ELOOP`): sb writes its wrappers as regular files,
/// so the link stays, as a user's own script does (sb-go followed it and
/// removed the link when its target carried the header). Anything else
/// that isn't a regular file (a directory, a FIFO) is the read error, as
/// sb-go's read of a directory was.
fn managed(path: &Path) -> Result<bool, WrapperError> {
    use rustix::fs::{Mode, OFlags};
    let inspect = |cause| WrapperError::Inspect {
        path: path.to_path_buf(),
        cause,
    };
    let flags = crate::verify::READ.union(OFlags::NOFOLLOW);
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => std::fs::File::from(fd),
        Err(rustix::io::Errno::NOENT | rustix::io::Errno::LOOP) => return Ok(false),
        Err(errno) => return Err(inspect(errno.into())),
    };
    if !file.metadata().map_err(inspect)?.is_file() {
        return Err(inspect(io::Error::other("not a regular file")));
    }
    let mut head = Vec::with_capacity(HEADER.len());
    file.take(HEADER.len() as u64)
        .read_to_end(&mut head)
        .map_err(|cause| WrapperError::Inspect {
            path: path.to_path_buf(),
            cause,
        })?;
    Ok(head == HEADER.as_bytes())
}

/// Remove the wrappers `previous` listed and `current` doesn't, each only
/// when it carries the header (sb-go's `removeStaleWrappers`): a user's own
/// script of the same name stays.
///
/// # Errors
///
/// [`WrapperError`]: an unsafe name, or a wrapper that can't be read or
/// removed.
pub fn remove_stale(
    layout: &Layout,
    previous: &[String],
    current: &[String],
) -> Result<(), WrapperError> {
    for name in previous.iter().filter(|name| !current.contains(name)) {
        let path = wrapper_path(&layout.wrappers, name)?;
        if managed(&path)? {
            std::fs::remove_file(&path).map_err(|cause| WrapperError::Remove { path, cause })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
