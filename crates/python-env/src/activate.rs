//! Generations on disk (python-env spec, steps 13 and 15; sb-go's
//! `python/activation.go`): a staged generation's activation by symlink
//! swap, a legacy venv directory adopted on the way, and the cleanup
//! after a run, which keeps only the active generation and its Python
//! release.

use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;
use tempfile::TempPath;

use crate::Layout;
use crate::manifest::{self, ManifestError};

/// Why a generation couldn't be activated, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum ActivateError {
    #[error("create Ansible releases directory: {0}")]
    Releases(io::Error),
    #[error("inspect active venv before switch: {0}")]
    Inspect(io::Error),
    #[error("create legacy generation: {0}")]
    LegacyDir(io::Error),
    #[error("adopt legacy venv: {0}")]
    Adopt(io::Error),
    #[error("activate Ansible venv: {0}")]
    Switch(io::Error),
}

/// Make `venv` the active venv (sb-go's `activateGenerationAt`): a legacy
/// directory at the active path (sb-go's layout before generations) moves
/// to `releases/legacy-<stamp>/venv` first; then a new symlink beside the
/// active path is renamed over it, so an active link names the old venv
/// or the new one at every moment (rename(2) replaces atomically,
/// <https://man7.org/linux/man-pages/man2/rename.2.html>; a legacy
/// directory leaves the path empty between its move and the rename). The temporary
/// link is tempfile's (`Builder::make_in`, which retries a taken name,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.make_in>;
/// `TempPath::persist` renames it, and a failed one removes it,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.persist>).
/// If the switch fails, a moved legacy directory is put back.
///
/// # Errors
///
/// [`ActivateError`]: the first part that fails; the active path is then
/// as it was, unless putting a legacy directory back failed too (sb-go
/// ignores that; the run log keeps it, and the directory stays under
/// `releases/legacy-<stamp>/`).
pub fn activate_generation(layout: &Layout, venv: &Path) -> Result<(), ActivateError> {
    activate_with(layout, venv, |temporary, link| {
        temporary.persist(link).map_err(|err| err.error)
    })
}

/// [`activate_generation`] with the switch's rename given (a test's seam
/// for a rename that fails).
fn activate_with(
    layout: &Layout,
    venv: &Path,
    rename: impl FnOnce(TempPath, &Path) -> io::Result<()>,
) -> Result<(), ActivateError> {
    let releases = open_releases(&layout.ansible_releases).map_err(ActivateError::Releases)?;
    let active = &layout.active_venv;
    let legacy = match found(std::fs::symlink_metadata(active))? {
        Found::Replaceable => None,
        Found::Legacy => {
            let id = format!("legacy-{}", crate::venv::stamp(jiff::Timestamp::now()));
            let dir = make_release(&releases, &id).map_err(ActivateError::LegacyDir)?;
            let moved = layout.ansible_releases.join(id).join("venv");
            // Into the directory just made, through its handle (renameat(2),
            // <https://docs.rs/rustix/1.1.6/rustix/fs/fn.renameat.html>).
            rustix::fs::renameat(rustix::fs::CWD, active, &dir, "venv")
                .map_err(|errno| ActivateError::Adopt(errno.into()))?;
            Some((dir, moved))
        }
    };
    let switched = switch(active, venv, rename);
    if switched.is_err()
        && let Some((dir, moved)) = legacy
        && let Err(err) = rustix::fs::renameat(&dir, "venv", rustix::fs::CWD, active)
    {
        // sb-go ignores this error; the run log keeps it.
        tracing::warn!(%err, from = %moved.display(), "could not put the legacy venv back");
    }
    switched.map_err(ActivateError::Switch)
}

/// How a releases directory, and each directory sb makes in one, is
/// opened: a directory only, never through a link at its last component
/// (open(2)'s `O_NOFOLLOW`, `O_DIRECTORY`:
/// <https://man7.org/linux/man-pages/man2/open.2.html>; rustix's `open`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>).
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// `dir` opened as [`DIRECTORY`]: a link or anything but a directory is
/// `<dir> is not a directory`; a loop of links among its parents
/// (`ELOOP` with no link at `dir` itself) is `<dir>: a loop of links in
/// its path`. The releases directories' parents are the Saltbox user's
/// (step 16), who could put a link in their place. sb's own entries
/// there are made, listed and removed through this handle; uv and the
/// manifest then work on their paths, which [`still_made`] ties back to
/// the directory made.
fn open_directory(dir: &Path) -> io::Result<OwnedFd> {
    let dir: PathBuf = dir.components().collect();
    match rustix::fs::open(&dir, DIRECTORY, Mode::empty()) {
        Err(Errno::LOOP)
            if !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_symlink()) =>
        {
            Err(io::Error::new(
                io::Error::from(Errno::LOOP).kind(),
                format!("{}: a loop of links in its path", dir.display()),
            ))
        }
        Err(Errno::LOOP | Errno::NOTDIR) => Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} is not a directory", dir.display()),
        )),
        opened => Ok(opened?),
    }
}

/// `releases` made when missing (mode 0755, as its missing parents) and
/// opened ([`open_directory`]): a link there is refused before anything
/// is made through it.
///
/// # Errors
///
/// The directory can't be made or opened, or isn't a directory.
pub(crate) fn open_releases(releases: &Path) -> io::Result<OwnedFd> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(releases)?;
    open_directory(releases)
}

/// A new directory `name` in the `releases` handle, mode 0755 (the umask
/// applies, as to `DirBuilder`'s), made and opened beneath it (rustix's
/// `mkdirat`, <https://docs.rs/rustix/1.1.6/rustix/fs/fn.mkdirat.html>,
/// and `openat`).
///
/// # Errors
///
/// It exists already, or can't be made or opened.
pub(crate) fn make_release(releases: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    rustix::fs::mkdirat(releases, name, Mode::from_raw_mode(0o755))?;
    Ok(rustix::fs::openat(
        releases,
        name,
        DIRECTORY,
        Mode::empty(),
    )?)
}

/// Whether `path` still names the directory `held` holds: `lstat`'s
/// device and inode against the handle's `fstat` (rustix's `fstat` and
/// `lstat`, <https://docs.rs/rustix/1.1.6/rustix/fs/fn.fstat.html>,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.lstat.html>). uv works on
/// the path; this ties what it made to the directory sb made.
///
/// # Errors
///
/// `path` is gone, is another file or directory, or either can't be
/// read: `<path> was replaced during the build`, or the stat's error.
pub(crate) fn still_made(held: &OwnedFd, path: &Path) -> io::Result<()> {
    let made = rustix::fs::fstat(held)?;
    let now = match rustix::fs::lstat(path) {
        Err(Errno::NOENT) => None,
        found => Some(found?),
    };
    match now {
        Some(now) if now.st_dev == made.st_dev && now.st_ino == made.st_ino => Ok(()),
        _ => Err(io::Error::other(format!(
            "{} was replaced during the build",
            path.display()
        ))),
    }
}

/// The entry `name` of the directory `dir` holds, removed: a file or a
/// link unlinked itself (unlink(2) answers `EISDIR` for a directory,
/// <https://man7.org/linux/man-pages/man2/unlink.2.html>), a directory
/// with everything under it by std's `remove_dir_all`, which opens each
/// level beneath the one above without following a link
/// (<https://doc.rust-lang.org/1.100.1/std/fs/fn.remove_dir_all.html>),
/// given the path through `dir`'s `/proc/self/fd` link, so the walk
/// starts in the directory `dir` holds whatever its path names now
/// (`proc_pid_fd(5)`,
/// <https://man7.org/linux/man-pages/man5/proc_pid_fd.5.html>; as
/// sb-host's apt sources write through their handle). `/proc` is always
/// mounted on a Saltbox host; checked once before the walk, a missing one
/// is an error rather than a `NotFound` read as nothing to remove. A
/// missing `name` is nothing to remove: unlink(2)'s `ENOENT`. Why not a
/// walk of sb's own over `openat` and `unlinkat`: std's is that walk
/// already. Why not cap-std's `Dir::remove_dir_all`, which needs no
/// `/proc`: it would be a new dependency for this one walk.
fn remove_entry(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    remove_entry_through(dir, name, Path::new(PROC_FDS))
}

/// Where a process's open descriptors are links (`proc_pid_fd(5)`).
const PROC_FDS: &str = "/proc/self/fd";

/// [`remove_entry`] with the descriptors' folder as `fds` (a test's seam
/// for a missing `/proc`).
fn remove_entry_through(dir: &OwnedFd, name: &OsStr, fds: &Path) -> io::Result<()> {
    match rustix::fs::unlinkat(dir, name, AtFlags::empty()) {
        Err(Errno::NOENT) => Ok(()),
        Err(Errno::ISDIR) => {
            if !fds.is_dir() {
                return Err(io::Error::other(format!(
                    "{} is missing: /proc must be mounted to remove a directory",
                    fds.display()
                )));
            }
            std::fs::remove_dir_all(fds.join(dir.as_raw_fd().to_string()).join(name))
        }
        removed => Ok(removed?),
    }
}

/// `child`, an entry directly inside `releases`, removed through a handle
/// on `releases` ([`open_directory`], [`remove_entry`]): never through a
/// link there. A missing `child` is nothing to remove; `releases` is
/// sb's, there whenever a release of this run is removed.
///
/// # Errors
///
/// `child` isn't directly inside `releases`; `releases` is missing, isn't
/// a directory or can't be opened; the removal's error.
pub(crate) fn remove_release(releases: &Path, child: &Path) -> io::Result<()> {
    let name = match child.file_name() {
        Some(name) if direct_child(child, releases) => name,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} is not directly under {}",
                    child.display(),
                    releases.display()
                ),
            ));
        }
    };
    remove_entry(&open_directory(releases)?, name)
}

/// What the active path holds before a switch.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// Nothing, a link, or any other non-directory (a file there, which
    /// sb-go refuses; python-env spec, difference 17): the switch
    /// replaces it.
    Replaceable,
    /// A real directory: sb-go's legacy venv, adopted first.
    Legacy,
}

/// The active path as `lstat` found it (`meta`).
fn found(meta: io::Result<std::fs::Metadata>) -> Result<Found, ActivateError> {
    match meta {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Found::Replaceable),
        Err(err) => Err(ActivateError::Inspect(err)),
        Ok(meta) if meta.is_dir() => Ok(Found::Legacy),
        Ok(_) => Ok(Found::Replaceable),
    }
}

/// `link` replaced by a symlink to `target` (sb-go's `atomicSymlink`).
fn switch(
    link: &Path,
    target: &Path,
    rename: impl FnOnce(TempPath, &Path) -> io::Result<()>,
) -> io::Result<()> {
    // The layout's active path always has a parent (`/srv/ansible`).
    let dir = link.parent().unwrap_or(link);
    let temporary = tempfile::Builder::new()
        .prefix(".link-")
        .make_in(dir, |path| std::os::unix::fs::symlink(target, path))?;
    rename(temporary.into_temp_path(), link)
}

/// Why old generations couldn't be cleaned, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum CleanupError {
    #[error("inspect obsolete previous venv link: {0}")]
    InspectPrevious(io::Error),
    #[error("obsolete previous venv path {} is not a symlink", .0.display())]
    PreviousNotLink(PathBuf),
    #[error("remove obsolete previous venv link: {0}")]
    RemovePrevious(io::Error),
    #[error("resolve active generation {}: {cause}", path.display())]
    Resolve { path: PathBuf, cause: io::Error },
    #[error(
        "active generation {} is not directly under managed releases {}",
        generation.display(),
        releases.display()
    )]
    GenerationOutside {
        generation: PathBuf,
        releases: PathBuf,
    },
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// The active manifest lacks a field (sb-go would read a zero value
    /// and fail on the Python release below).
    #[error("generation manifest {} is incomplete", .0.join(manifest::FILE).display())]
    Incomplete(PathBuf),
    #[error(
        "active Python installation {install} is not directly under managed releases {}",
        releases.display()
    )]
    PythonOutside { install: String, releases: PathBuf },
    /// A releases directory that is a link or a file (python-env spec,
    /// step 15): never listed or emptied.
    #[error("releases {} is not a directory", .0.display())]
    NotDirectory(PathBuf),
    #[error("read releases {}: {cause}", dir.display())]
    List { dir: PathBuf, cause: io::Error },
    #[error("remove unretained release {}: {cause}", path.display())]
    Remove { path: PathBuf, cause: io::Error },
}

/// Whether `path` is one entry directly inside `root`, compared by their
/// components as sb-go's `directChildOf` compares by `filepath.Rel`
/// (lexically: neither is resolved).
pub(crate) fn direct_child(path: &Path, root: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(root) else {
        return false;
    };
    let mut parts = rest.components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// `resolved`, a fully resolved generation path, as the entry of
/// `releases` it is: `releases/<name>` when its parent is where
/// `releases` resolves to (std's `canonicalize`,
/// <https://doc.rust-lang.org/1.100.1/std/fs/fn.canonicalize.html>), so
/// a link above `releases` (`/srv` on another disk) still finds it;
/// `None` when it is elsewhere or `releases` can't be resolved.
pub(crate) fn release_entry(resolved: &Path, releases: &Path) -> Option<PathBuf> {
    let name = resolved.file_name()?;
    let releases_clean: PathBuf = releases.components().collect();
    // `releases` itself must be a real directory (not a symlink); a symlink
    // in an ancestor (such as `/srv` on another disk) is still allowed.
    if !std::fs::symlink_metadata(&releases_clean).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    let releases_resolved = std::fs::canonicalize(&releases_clean).ok()?;
    (resolved.parent() == Some(releases_resolved.as_path())).then(|| releases.join(name))
}

/// Keep only the active generation and its Python release (sb-go's
/// `cleanupGenerations`): an obsolete `previous` link goes first; the
/// active link is resolved (std's `canonicalize`, as Go's
/// `filepath.EvalSymlinks`) and its generation must be directly under
/// `releases/`, resolved too ([`release_entry`]), its manifest naming a
/// Python release directly under
/// Python's `releases/`; then every other entry of both `releases/`
/// directories is removed. Nothing outside the two is touched (Saltbox's
/// `python` role installs into `/srv/python` too).
///
/// # Errors
///
/// [`CleanupError`]: the first check or removal that fails; when a check
/// fails, nothing but the obsolete `previous` link (removed first, as
/// sb-go does) is gone.
pub fn cleanup_generations(layout: &Layout) -> Result<(), CleanupError> {
    remove_previous_link(&layout.ansible.join("previous"))?;
    let target =
        std::fs::canonicalize(&layout.active_venv).map_err(|cause| CleanupError::Resolve {
            path: layout.active_venv.clone(),
            cause,
        })?;
    let generation = target.parent().unwrap_or(&target).to_path_buf();
    let Some(kept) = release_entry(&generation, &layout.ansible_releases) else {
        return Err(CleanupError::GenerationOutside {
            generation,
            releases: layout.ansible_releases.clone(),
        });
    };
    let active =
        manifest::read(&generation)?.ok_or_else(|| CleanupError::Incomplete(generation.clone()))?;
    let install = PathBuf::from(&active.python_install);
    if active.python_install.is_empty() || !direct_child(&install, &layout.python_releases) {
        return Err(CleanupError::PythonOutside {
            install: active.python_install,
            releases: layout.python_releases.clone(),
        });
    }
    remove_others(&layout.ansible_releases, &kept)?;
    remove_others(&layout.python_releases, &install)?;
    // The kept release's manifest only (decision 25): sb's own directory.
    remove_others(
        &layout.python_manifests,
        &crate::verify::manifest_path(layout, &install),
    )
}

/// Remove `path` when it is the obsolete `previous` symlink; a missing
/// one is fine, anything else there an error (sb-go's
/// `removeObsoletePreviousLink`).
fn remove_previous_link(path: &Path) -> Result<(), CleanupError> {
    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(cause) => Err(CleanupError::InspectPrevious(cause)),
        Ok(meta) if !meta.file_type().is_symlink() => {
            Err(CleanupError::PreviousNotLink(path.to_path_buf()))
        }
        Ok(_) => std::fs::remove_file(path).map_err(CleanupError::RemovePrevious),
    }
}

/// Remove every entry of `root` but `keep` (sb-go's
/// `removeUnretainedDirectories`); a missing `root` has none, and a
/// `root` that is a link is refused (sb-go followed it). A symlink entry
/// is removed itself, never followed.
fn remove_others(root: &Path, keep: &Path) -> Result<(), CleanupError> {
    remove_others_with(root, keep, || {})
}

/// [`remove_others`] with `between` run once `root` is opened, before
/// it is listed (a test's seam for a swap there).
fn remove_others_with(
    root: &Path,
    keep: &Path,
    between: impl FnOnce(),
) -> Result<(), CleanupError> {
    let listed = |cause: io::Error| CleanupError::List {
        dir: root.to_path_buf(),
        cause,
    };
    // `root`'s parent is the Saltbox user's (step 16): a link there would
    // have root empty whatever it points at. Opened once without
    // following one, then listed and emptied through that handle
    // (rustix's `Dir::read_from`,
    // <https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html#method.read_from>),
    // so a link swapped in after the check is never followed either.
    let dir = match open_directory(root) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotADirectory => {
            return Err(CleanupError::NotDirectory(root.to_path_buf()));
        }
        opened => opened.map_err(listed)?,
    };
    between();
    for entry in rustix::fs::Dir::read_from(&dir).map_err(|errno| listed(errno.into()))? {
        let entry = entry.map_err(|errno| listed(errno.into()))?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let path = root.join(name);
        if path == keep {
            continue;
        }
        remove_entry(&dir, name).map_err(|cause| CleanupError::Remove { path, cause })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
