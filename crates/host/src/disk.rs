//! Disk space (host spec, "Disk space"; sb-go's `CheckDiskSpace` in
//! host/system.go): refuse to go on with under 2 GiB free on a filesystem
//! a command writes to, in sb-go's words.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

/// The least free space a checked filesystem needs: sb-go's 2 GiB.
const MIN_FREE: u64 = 2 * 1024 * 1024 * 1024;

/// What `statvfs` says about a filesystem, the fields sb reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// `f_blocks`: its size in `f_frsize` units.
    pub blocks: u64,
    /// `f_bavail`: the blocks an unprivileged user may still use.
    pub bavail: u64,
    /// `f_frsize`: the fragment size, POSIX's unit for the counts.
    pub frsize: u64,
    /// `f_fsid`: which filesystem it is.
    pub fsid: u64,
}

/// Why a disk check fails, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    /// Under 2 GiB free.
    #[error(
        "INSUFFICIENT DISK SPACE - Install cancelled: {path} is {used:.1}% full ({free} free). \
         Free up space on {path} before continuing",
        path = path.display(),
        free = format_bytes(*free)
    )]
    Insufficient {
        /// The checked path, as resolved.
        path: PathBuf,
        /// sb-go's used percentage.
        used: f64,
        /// The free bytes.
        free: u64,
    },
    /// The filesystem couldn't be read, or reported zero blocks.
    #[error("unable to check disk usage for {}: {cause}", path.display())]
    Unreadable {
        /// The checked path, as resolved.
        path: PathBuf,
        /// Why not.
        cause: io::Error,
    },
}

/// A filesystem's figures, as sb-go computes them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Usage {
    total: u64,
    free: u64,
    used_percent: f64,
    fsid: u64,
}

/// The disk checks, with the `statvfs` they read and the lookup that
/// tells a missing path from one that can't be looked up.
#[derive(Debug, Clone)]
pub struct Disk {
    statvfs: fn(&Path) -> io::Result<Stats>,
    lookup: fn(&Path) -> io::Result<bool>,
}

impl Default for Disk {
    fn default() -> Self {
        Self::new()
    }
}

impl Disk {
    /// The system's `statvfs`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            statvfs,
            lookup: Path::try_exists,
        }
    }

    /// Read filesystems with `statvfs` instead (tests;
    /// M-MOCKABLE-SYSCALLS).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_statvfs(mut self, statvfs: fn(&Path) -> io::Result<Stats>) -> Self {
        self.statvfs = statvfs;
        self
    }

    /// Look paths up with `lookup` instead of std's `Path::try_exists`
    /// (tests: a lookup error root can't cause in a temporary directory;
    /// M-MOCKABLE-SYSCALLS).
    #[cfg(test)]
    #[must_use]
    pub fn with_lookup(mut self, lookup: fn(&Path) -> io::Result<bool>) -> Self {
        self.lookup = lookup;
        self
    }

    /// Refuse when a filesystem holding one of `paths` has under 2 GiB
    /// free (sb-go's `CheckDiskSpace`).
    ///
    /// Each path resolves to its nearest existing ancestor, and each
    /// filesystem is checked once, by its `f_fsid`. Only a path that isn't
    /// there walks up: one whose lookup fails otherwise (a symlink loop,
    /// a permission error, a file where a folder on the path belongs
    /// (ENOTDIR), a failing mount) is unreadable, not absent. Free space is
    /// `f_bavail × f_frsize` (sb-go used `f_bsize`; host spec, difference
    /// 10). The run log gets each filesystem's figures and each skipped
    /// duplicate.
    ///
    /// # Errors
    ///
    /// [`DiskError::Insufficient`] for the first filesystem under 2 GiB
    /// free; [`DiskError::Unreadable`] when one can't be read or reports
    /// zero blocks, or a path or ancestor can't be looked up.
    ///
    /// `statvfs` blocks, as a hung network or FUSE mount can make it: on a
    /// runtime, call this under `spawn_blocking`.
    pub fn check_disk_space<P: AsRef<Path>>(&self, paths: &[P]) -> Result<(), DiskError> {
        let mut seen = HashSet::new();
        let mut filesystems: HashMap<u64, PathBuf> = HashMap::new();
        for path in paths {
            let path = nearest_existing(path.as_ref(), self.lookup)?;
            if !seen.insert(path.clone()) {
                continue;
            }
            let usage = self.usage(&path)?;
            if let Some(first) = filesystems.get(&usage.fsid) {
                tracing::info!(
                    path = %path.display(),
                    same_as = %first.display(),
                    "disk usage skipped: same filesystem"
                );
                continue;
            }
            filesystems.insert(usage.fsid, path.clone());
            tracing::info!(
                path = %path.display(),
                total = %format_bytes(usage.total),
                free = %format_bytes(usage.free),
                used = %format!("{:.1}%", usage.used_percent),
                "disk usage"
            );
            if usage.free < MIN_FREE {
                return Err(insufficient(&path, usage.used_percent, usage.free));
            }
        }
        Ok(())
    }

    /// The free space on the filesystem holding `path` (its nearest
    /// existing ancestor): `f_bavail × f_frsize`, the figure
    /// [`Disk::check_disk_space`] compares (ops spec's amendment; bench's
    /// disk test).
    ///
    /// # Errors
    ///
    /// [`DiskError::Unreadable`] when the filesystem can't be read or
    /// reports zero blocks, or the path or an ancestor can't be looked up.
    pub fn free_space(&self, path: &Path) -> Result<u64, DiskError> {
        Ok(self.usage(&nearest_existing(path, self.lookup)?)?.free)
    }

    /// sb-go's `getDiskUsage` on an existing `path`.
    fn usage(&self, path: &Path) -> Result<Usage, DiskError> {
        let unreadable = |cause| DiskError::Unreadable {
            path: path.to_path_buf(),
            cause,
        };
        let stats = (self.statvfs)(path).map_err(unreadable)?;
        if stats.blocks == 0 {
            return Err(unreadable(io::Error::other(format!(
                "filesystem stats for {} reported zero blocks",
                path.display()
            ))));
        }
        let used = stats.blocks.saturating_sub(stats.bavail);
        Ok(Usage {
            total: stats.blocks.saturating_mul(stats.frsize),
            free: stats.bavail.saturating_mul(stats.frsize),
            used_percent: to_f64(used) / to_f64(stats.blocks) * 100.0,
            fsid: stats.fsid,
        })
    }
}

/// [`Disk::check_disk_space`] with the system's `statvfs`.
///
/// # Errors
///
/// As [`Disk::check_disk_space`].
pub fn check_disk_space<P: AsRef<Path>>(paths: &[P]) -> Result<(), DiskError> {
    Disk::new().check_disk_space(paths)
}

/// [`Disk::free_space`] with the system's `statvfs`.
///
/// # Errors
///
/// As [`Disk::free_space`].
pub fn free_space(path: &Path) -> Result<u64, DiskError> {
    Disk::new().free_space(path)
}

/// The failure for a full disk at `path`, 100% used and nothing free:
/// install's hidden `--force-disk-full` (sb-go's `DiskSpaceError`).
#[must_use]
pub fn disk_space_error(path: &Path) -> DiskError {
    insufficient(path, 100.0, 0)
}

fn insufficient(path: &Path, used: f64, free: u64) -> DiskError {
    DiskError::Insufficient {
        path: path.to_path_buf(),
        used,
        free,
    }
}

/// rustix's `statvfs`
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.statvfs.html>).
fn statvfs(path: &Path) -> io::Result<Stats> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(Stats {
        blocks: stats.f_blocks,
        bavail: stats.f_bavail,
        frsize: stats.f_frsize,
        fsid: stats.f_fsid,
    })
}

/// sb-go's `nearestExistingPath`: `path` itself or its nearest ancestor
/// that exists (following symlinks, as Go's `os.Stat`), or `.`
/// for a relative path none of whose ancestors does (an absolute one always
/// reaches `/`). `.` and repeated separators drop out as `filepath.Clean`
/// drops them (std's `Path::components`); a `..` stays, which a caller's
/// absolute paths never hold.
///
/// Each step asks `lookup`, std's `Path::try_exists` in production: `false`
/// only for a path that isn't there (a dangling link included), an error
/// for any other failure, ENOTDIR (a file where a folder on the path
/// belongs) included
/// (<https://doc.rust-lang.org/std/path/struct.Path.html#method.try_exists>).
/// Such an error is [`DiskError::Unreadable`] naming that path, where
/// sb-go walks up past it and measures a parent's filesystem (host spec,
/// difference 15).
fn nearest_existing(
    path: &Path,
    lookup: fn(&Path) -> io::Result<bool>,
) -> Result<PathBuf, DiskError> {
    let clean: PathBuf = path.components().collect();
    for ancestor in clean.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match lookup(ancestor) {
            Ok(true) => return Ok(ancestor.to_path_buf()),
            Ok(false) => {}
            Err(cause) => {
                return Err(DiskError::Unreadable {
                    path: ancestor.to_path_buf(),
                    cause,
                });
            }
        }
    }
    Ok(PathBuf::from("."))
}

/// sb-go's `formatBytes`: `N B` under 1 KiB, else one decimal in the
/// largest binary unit, up to EiB. Why not indicatif's `BinaryBytes`: it
/// prints two decimals, and sb-go's text has one.
fn format_bytes(bytes: u64) -> String {
    const UNIT: u64 = 1024;
    if bytes < UNIT {
        return format!("{bytes} B");
    }
    let (mut div, mut exp) = (UNIT, 0);
    let mut n = bytes / UNIT;
    while n >= UNIT {
        div *= UNIT;
        exp += 1;
        n /= UNIT;
    }
    let unit = ['K', 'M', 'G', 'T', 'P', 'E'][exp];
    format!("{:.1} {unit}iB", to_f64(bytes) / to_f64(div))
}

/// `value` as the nearest `f64`, as Go's `float64(uint64)` converts it:
/// both halves convert exactly, and their sum rounds once, to nearest.
/// Why this and not a library: std has no `u64` to `f64` conversion but
/// `as` (CONSTRAINTS.md's E2 records the same gap for `i64`), and
/// num-traits' `to_f64` is that `as`; `as` itself would need a
/// `cast_precision_loss` exception.
fn to_f64(value: u64) -> f64 {
    let high = u32::try_from(value >> 32).unwrap_or(u32::MAX);
    let low = u32::try_from(value & u64::from(u32::MAX)).unwrap_or(u32::MAX);
    f64::from(high) * 4_294_967_296.0 + f64::from(low)
}

#[cfg(test)]
mod tests;
