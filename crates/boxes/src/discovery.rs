//! Where the config is: boxes' lookup order, and reading a config file
//! within sb's limits.
//!
//! Ported from boxes 2.3.2's `src/discovery.c` (Copyright (c) 1999-2026
//! Thomas Jensen and the boxes contributors, GPL-3.0-only). The only I/O
//! of the crate: a file is opened without blocking and read only when it
//! is a regular file (a FIFO can't hang a login), as sb's other readers
//! of Saltbox's files do.

use std::ffi::{OsStr, OsString};
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{FileType, Mode, OFlags};

use crate::{Lookup, Messages};

/// discovery.c, `locate_config_in_dir`: the names boxes tries in a
/// directory, in its order (not the MinGW list).
const CONFIG_NAMES: [&str; 4] = [".boxes", "box-designs", "boxes-config", "boxes"];

/// sb's limit on a config file (boxes spec, "Limits"): Ubuntu's largest
/// is 82 KB.
pub(crate) const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// Why a config file wasn't read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    /// It doesn't open, or isn't a regular file.
    Unreadable,
    /// It's over [`MAX_CONFIG_BYTES`].
    TooLarge,
}

/// Opens `path` for reading as a regular file only, with its size, as
/// sb-toilet opens a font (`caca/file.rs`, `open`): the path is checked
/// to be a regular file before it is opened, so a device's driver isn't
/// opened unless the path is swapped in between; the open doesn't block
/// (`O_NONBLOCK`, a FIFO swapped in can't hang a login) and takes no
/// controlling terminal; the descriptor is checked to be the same regular
/// file after.
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>
fn open_regular(path: &Path) -> Result<(std::fs::File, u64), Unread> {
    // stat follows symbolic links, as the open does.
    let before = rustix::fs::stat(path).map_err(|_| Unread::Unreadable)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return Err(Unread::Unreadable);
    }
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty()).map_err(|_| Unread::Unreadable)?;
    let stat = rustix::fs::fstat(&fd).map_err(|_| Unread::Unreadable)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || (stat.st_dev, stat.st_ino) != (before.st_dev, before.st_ino)
    {
        return Err(Unread::Unreadable);
    }
    let size = u64::try_from(stat.st_size).unwrap_or(u64::MAX);
    Ok((std::fs::File::from(fd), size))
}

/// A config file's bytes, within sb's limit.
///
/// # Errors
/// [`Unread`]: it doesn't open, isn't a regular file, or is too large.
pub(crate) fn read_config(path: &Path) -> Result<Vec<u8>, Unread> {
    let (file, size) = open_regular(path)?;
    if size > MAX_CONFIG_BYTES {
        return Err(Unread::TooLarge);
    }
    // Room for the size fstat gave: `take` hides it from `read_to_end`.
    let mut buf = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    // One byte past the limit shows a file that grew since its fstat.
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Unread::Unreadable)?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > MAX_CONFIG_BYTES {
        return Err(Unread::TooLarge);
    }
    Ok(buf)
}

/// discovery.c: `can_read_file`: it opens, and isn't a directory (sb:
/// a regular file only).
pub(crate) fn can_read_file(path: &OsStr) -> bool {
    !path.is_empty() && open_regular(Path::new(path)).is_ok()
}

/// discovery.c: `can_read_dir`: `opendir` succeeds.
fn can_read_dir(path: &OsStr) -> bool {
    !path.is_empty() && std::fs::read_dir(path).is_ok()
}

/// discovery.c: `combine`: `dir` and `name`, with one slash between
/// them unless `dir` ends in one (`Path::join`'s bytes, for a directory
/// that isn't empty and a relative name).
fn combine(dir: &OsStr, name: &str) -> OsString {
    Path::new(dir).join(name).into_os_string()
}

/// discovery.c: `locate_config_in_dir`.
fn locate_in_dir(dir: &OsStr) -> Option<OsString> {
    CONFIG_NAMES
        .iter()
        .map(|name| combine(dir, name))
        .find(|f| can_read_file(f))
}

/// discovery.c: `locate_config_file_or_dir`, for `$BOXES`.
fn locate_file_or_dir(path: &OsStr, msgs: &mut Messages) -> Option<OsString> {
    const FROM: &str = " from BOXES environment variable";
    let shown = crate::shown(path.as_bytes());
    if can_read_file(path) {
        Some(path.to_owned())
    } else if can_read_dir(path) {
        let found = locate_in_dir(path);
        if found.is_none() {
            msgs.plain(&format!(
                "Couldn't find config file in directory '{shown}'{FROM}"
            ));
        }
        found
    } else {
        msgs.plain(&format!("Couldn't find config file at '{shown}'{FROM}"));
        None
    }
}

/// `from_env_var`: a variable's value with `suffix` added.
fn with_suffix(value: Option<&PathBuf>, suffix: &str) -> Option<OsString> {
    value.map(|v| {
        let mut s = v.as_os_str().to_owned();
        s.push(suffix);
        s
    })
}

/// How discovery ended without a config.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotFound {
    /// boxes' `Can't find config file.`
    Nowhere,
    /// `$BOXES` names nothing usable (its message printed).
    FromBoxes,
}

/// discovery.c: `discover_config_file(0)`: `$BOXES`, then the user's
/// directories, then the global locations.
///
/// # Errors
/// [`NotFound`], its message printed.
pub(crate) fn discover(lookup: &Lookup, msgs: &mut Messages) -> Result<OsString, NotFound> {
    if let Some(boxes) = &lookup.boxes {
        return locate_file_or_dir(boxes.as_os_str(), msgs).ok_or(NotFound::FromBoxes);
    }
    let user = [
        with_suffix(lookup.home.as_ref(), ""),
        with_suffix(lookup.xdg_config_home.as_ref(), "/boxes"),
        with_suffix(lookup.home.as_ref(), "/.config/boxes"),
    ];
    let found = user
        .iter()
        .flatten()
        .find_map(|dir| can_read_dir(dir).then(|| locate_in_dir(dir)).flatten());
    found.or_else(|| global(lookup)).ok_or_else(|| {
        msgs.plain("Can't find config file.");
        NotFound::Nowhere
    })
}

/// `discover_config_file(1)`: the global file, then the global
/// directories (`parent :global:`).
pub(crate) fn global(lookup: &Lookup) -> Option<OsString> {
    if can_read_file(lookup.global_file.as_os_str()) {
        return Some(lookup.global_file.as_os_str().to_owned());
    }
    lookup.global_dirs.iter().find_map(|dir| {
        can_read_dir(dir.as_os_str())
            .then(|| locate_in_dir(dir.as_os_str()))
            .flatten()
    })
}

#[cfg(test)]
mod tests;
