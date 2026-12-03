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
mod tests {
    use super::*;

    fn lookup(root: &Path) -> Lookup {
        Lookup {
            boxes: None,
            home: None,
            xdg_config_home: None,
            global_file: root.join("etc/boxes/boxes-config"),
            global_dirs: vec![
                root.join("etc/xdg/boxes"),
                root.join("usr/local/share/boxes"),
                root.join("usr/share/boxes"),
            ],
        }
    }

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }

    fn found(l: &Lookup) -> Result<OsString, NotFound> {
        let mut msgs = Messages::new(String::new(), false);
        discover(l, &mut msgs)
    }

    #[test]
    fn each_step_in_boxes_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut l = lookup(root);
        assert_eq!(found(&l), Err(NotFound::Nowhere));
        // Later steps first, so each new one must win over them.
        put(&root.join("usr/share/boxes/boxes"));
        assert_eq!(found(&l).unwrap(), root.join("usr/share/boxes/boxes"));
        put(&root.join("usr/local/share/boxes/boxes-config"));
        assert_eq!(
            found(&l).unwrap(),
            root.join("usr/local/share/boxes/boxes-config")
        );
        put(&root.join("etc/xdg/boxes/box-designs"));
        assert_eq!(found(&l).unwrap(), root.join("etc/xdg/boxes/box-designs"));
        put(&root.join("etc/boxes/boxes-config"));
        assert_eq!(found(&l).unwrap(), root.join("etc/boxes/boxes-config"));
        l.home = Some(root.join("home"));
        put(&root.join("home/.config/boxes/.boxes"));
        assert_eq!(found(&l).unwrap(), root.join("home/.config/boxes/.boxes"));
        l.xdg_config_home = Some(root.join("xdg"));
        put(&root.join("xdg/boxes/boxes"));
        assert_eq!(found(&l).unwrap(), root.join("xdg/boxes/boxes"));
        put(&root.join("home/box-designs"));
        assert_eq!(found(&l).unwrap(), root.join("home/box-designs"));
        put(&root.join("home/.boxes"));
        assert_eq!(found(&l).unwrap(), root.join("home/.boxes"));
        l.boxes = Some(root.join("usr/share/boxes"));
        assert_eq!(found(&l).unwrap(), root.join("usr/share/boxes/boxes"));
    }

    #[test]
    fn boxes_names_nothing_or_an_empty_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = lookup(dir.path());
        put(&dir.path().join("etc/boxes/boxes-config"));
        l.boxes = Some(dir.path().join("nowhere"));
        let mut msgs = Messages::new(String::new(), false);
        assert_eq!(discover(&l, &mut msgs), Err(NotFound::FromBoxes));
        let shown = dir.path().join("nowhere").display().to_string();
        assert_eq!(
            msgs.lines(),
            vec![format!(
                "boxes: Couldn't find config file at '{shown}' from BOXES environment variable"
            )]
        );
        l.boxes = Some(dir.path().join("etc/xdg"));
        std::fs::create_dir_all(dir.path().join("etc/xdg")).unwrap();
        let mut msgs = Messages::new(String::new(), false);
        assert_eq!(discover(&l, &mut msgs), Err(NotFound::FromBoxes));
        assert!(msgs.lines()[0].contains("Couldn't find config file in directory"));
    }

    #[test]
    fn a_directory_named_like_a_config_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = lookup(dir.path());
        std::fs::create_dir_all(dir.path().join("home/.boxes")).unwrap();
        put(&dir.path().join("home/boxes"));
        l.home = Some(dir.path().join("home/"));
        assert_eq!(found(&l).unwrap(), dir.path().join("home/boxes"));
        l.home = Some(PathBuf::new());
        assert_eq!(
            found(&l),
            Err(NotFound::Nowhere),
            "an empty HOME opens nothing"
        );
    }

    #[test]
    fn global_only_for_parent_global() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = lookup(dir.path());
        l.home = Some(dir.path().join("home"));
        put(&dir.path().join("home/.boxes"));
        assert_eq!(global(&l), None);
        put(&dir.path().join("usr/share/boxes/.boxes"));
        assert_eq!(
            global(&l).unwrap(),
            dir.path().join("usr/share/boxes/.boxes")
        );
    }

    #[test]
    fn reading_keeps_to_regular_files_and_the_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("c");
        std::fs::write(&file, "BOX x").unwrap();
        assert_eq!(read_config(&file).unwrap(), b"BOX x");
        assert_eq!(read_config(dir.path()), Err(Unread::Unreadable));
        assert_eq!(
            read_config(&dir.path().join("none")),
            Err(Unread::Unreadable)
        );
        let big = std::fs::File::create(dir.path().join("big")).unwrap();
        big.set_len(MAX_CONFIG_BYTES + 1).unwrap();
        assert_eq!(read_config(&dir.path().join("big")), Err(Unread::TooLarge));
        let edge = std::fs::File::create(dir.path().join("edge")).unwrap();
        edge.set_len(MAX_CONFIG_BYTES).unwrap();
        assert_eq!(
            read_config(&dir.path().join("edge")).unwrap().len(),
            4 * 1024 * 1024
        );
    }

    /// The buffer is sized once, from the file's size.
    #[test]
    fn a_config_is_read_into_a_buffer_of_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("c");
        std::fs::write(&file, "BOX x\n".repeat(100)).unwrap();
        let read = read_config(&file).unwrap();
        assert_eq!((read.len(), read.capacity()), (600, 600));
    }

    #[test]
    fn a_fifo_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        assert!(!can_read_file(fifo.as_os_str()));
        assert_eq!(read_config(&fifo), Err(Unread::Unreadable));
    }

    #[test]
    fn a_link_to_a_fifo_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let link = dir.path().join("boxes");
        std::os::unix::fs::symlink(&fifo, &link).unwrap();
        assert!(!can_read_file(link.as_os_str()));
        assert_eq!(read_config(&link), Err(Unread::Unreadable));
        let file = dir.path().join("real");
        std::fs::write(&file, "x").unwrap();
        let to_file = dir.path().join("to-file");
        std::os::unix::fs::symlink(&file, &to_file).unwrap();
        assert_eq!(
            read_config(&to_file).unwrap(),
            b"x",
            "a link to a file is read"
        );
    }

    #[test]
    fn combine_adds_one_slash() {
        assert_eq!(combine(OsStr::new("/a"), "b"), "/a/b");
        assert_eq!(combine(OsStr::new("/a/"), "b"), "/a/b");
    }
}
