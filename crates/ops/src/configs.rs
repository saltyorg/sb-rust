//! `copy_default_configs` (shared by setup and gha) and
//! `secure_existing_configs` (update's), ops spec "`copy_default_configs`"
//! and sb-go's saltbox/setup.go: each `<root>/defaults/*.default` names a
//! config file in the root, which can hold passwords and API keys. A
//! missing one is copied in, created exclusively with 0600; a present one
//! must be a regular file and gets 0600 through a handle that is checked
//! to be the same file, unless it has other hard links (then it is left
//! as it is, with a warning); its content is never touched. A default
//! must be a regular file with no other hard links, never a link. All of
//! it goes through handles on the root and its `defaults` held from the
//! listing on ([`Held`]). The texts are sb-go's.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use sb_term_ui::{Labels, Step};

/// The defaults' suffix.
const SUFFIX: &[u8] = b".default";

/// How a file is opened to be read: never through a link at its last
/// component, never blocking on a FIFO (open(2),
/// <https://man7.org/linux/man-pages/man2/open.2.html>; rustix's
/// `openat`, <https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>).
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::CLOEXEC);

/// How a root that may be a link is opened ([`RootLink::Follow`]): a
/// directory only (never a FIFO opened to block), its path followed.
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// How `defaults` beneath the root, and a root that may not be a link
/// ([`RootLink::Refuse`]), is opened: as [`FOLDER`], and never through a
/// link at its last component.
const DEFAULTS: OFlags = FOLDER.union(OFlags::NOFOLLOW);

/// Whether the root's own path may be a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootLink {
    /// Refused, as a `defaults` that is one is: setup's root, and
    /// update's ([`secure_existing_configs`]).
    Refuse,
    /// Followed: gha's root can be a link to the runner's checkout.
    Follow,
}

/// How a config file is created beneath the root: exclusively, so an
/// existing file or link is never opened.
const CREATE: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The root and its `defaults` folder, each held open from the listing to
/// the last config file: what is copied, checked and secured is opened
/// beneath these handles, so a link swapped in for the root or the
/// folder afterwards is never followed. The root's own path is followed
/// when it is opened only for gha ([`RootLink`]); `defaults` never is.
#[derive(Debug)]
struct Held {
    root: OwnedFd,
    defaults: OwnedFd,
}

/// A default file and the config file it stands for.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    /// The default's name in `defaults`.
    name: OsString,
    /// The config file's name in the root.
    stem: OsString,
    /// Both paths, for the texts.
    default: PathBuf,
    config: PathBuf,
}

/// The default files in `<root>/defaults`, in name order (Go's
/// `filepath.Glob` sorts), each with the config file it stands for in the
/// root, and the two folders held open ([`Held`]). A missing root or
/// directory has none, as the glob finds none.
///
/// # Errors
///
/// `error listing default config files: <cause>` when the root or the
/// directory can't be opened (a `defaults` that is a link included) or
/// read; `... <root> must not be a symlink` for a root that is one when
/// `link` refuses it.
fn defaults(root: &Path, link: RootLink) -> anyhow::Result<Option<(Held, Vec<Entry>)>> {
    let root: PathBuf = root.components().collect();
    let listed = |err: Errno| {
        anyhow!(
            "error listing default config files: {}",
            io::Error::from(err)
        )
    };
    let flags = match link {
        RootLink::Refuse => DEFAULTS,
        RootLink::Follow => FOLDER,
    };
    let root_fd = match rustix::fs::open(&root, flags, Mode::empty()) {
        Err(Errno::NOENT) => return Ok(None),
        // open(2) answers `ENOTDIR` (or `ELOOP`) for a link with
        // `O_NOFOLLOW | O_DIRECTORY`; `lstat` names the link.
        Err(Errno::LOOP | Errno::NOTDIR)
            if link == RootLink::Refuse
                && std::fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_symlink()) =>
        {
            return Err(anyhow!(
                "error listing default config files: {} must not be a symlink",
                root.display()
            ));
        }
        opened => opened.map_err(listed)?,
    };
    let defaults_fd = match rustix::fs::openat(&root_fd, "defaults", DEFAULTS, Mode::empty()) {
        Err(Errno::NOENT) => return Ok(None),
        opened => opened.map_err(listed)?,
    };
    let dir = root.join("defaults");
    let mut found = Vec::new();
    // Listed through the handle (rustix's `Dir::read_from`,
    // <https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html#method.read_from>).
    for entry in rustix::fs::Dir::read_from(&defaults_fd).map_err(listed)? {
        let entry = entry.map_err(listed)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        // A name that is only the suffix stands for no file, nor do
        // `..default` and `...default`: the root and its parent.
        let Some(stem) = name
            .as_bytes()
            .strip_suffix(SUFFIX)
            .filter(|stem| !matches!(*stem, b"" | b"." | b".."))
        else {
            continue;
        };
        let stem = OsStr::from_bytes(stem);
        found.push(Entry {
            name: name.to_owned(),
            stem: stem.to_owned(),
            default: dir.join(name),
            config: root.join(stem),
        });
    }
    found.sort();
    let held = Held {
        root: root_fd,
        defaults: defaults_fd,
    };
    Ok(Some((held, found)))
}

/// The config file `entry` stands for, as `lstat` finds it beneath the
/// root's handle (rustix's `statat` with `AT_SYMLINK_NOFOLLOW`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.statat.html>); `None` when
/// it is missing.
///
/// # Errors
///
/// `could not check file <path>: <cause>`.
fn look(held: &Held, entry: &Entry) -> anyhow::Result<Option<rustix::fs::Stat>> {
    match rustix::fs::statat(
        &held.root,
        entry.stem.as_os_str(),
        AtFlags::SYMLINK_NOFOLLOW,
    ) {
        Err(Errno::NOENT) => Ok(None),
        Err(err) => Err(anyhow!(
            "could not check file {}: {}",
            entry.config.display(),
            io::Error::from(err)
        )),
        Ok(found) => Ok(Some(found)),
    }
}

/// Each missing config file copied from its default under `step` (a step
/// `Copying <name>.default` each), each present one secured (0600, as
/// [`secure_existing_configs`], its warnings shown under `step`). `link`
/// says whether `root` may be a link (gha's may).
///
/// # Errors
///
/// The listing's error, a destination that can't be inspected (`could
/// not check file <path>: <cause>`) or secured (as
/// [`secure_existing_configs`]), or a failed copy, shown in its step's
/// block (the error then carries the step's quiet `Exit`): a default
/// that is a link (`default configuration file <path> must not be a
/// symlink`), not a regular file (`default configuration file <path>
/// is not a regular file`) or one with other hard links (`default
/// configuration file <path> has other hard links`) among them.
pub async fn copy_default_configs(
    step: &mut Step,
    root: &Path,
    link: RootLink,
) -> anyhow::Result<()> {
    let Some((held, found)) = defaults(root, link)? else {
        return Ok(());
    };
    for entry in found {
        match look(&held, &entry)? {
            None => {
                let label = format!("Copying {}", entry.name.to_string_lossy());
                step.step(Labels::new(&label, &label), async |_| {
                    let source = open_default(&held, &entry)?;
                    copy(source, &held, &entry)
                })
                .await?;
            }
            Some(found) => {
                if let Some(skipped) = secure(&held, &entry, &found)? {
                    step.warn(skipped);
                }
            }
        }
    }
    Ok(())
}

/// Each config file in `root` that has a default secured without copying
/// anything (sb-go's `SecureExistingConfigFiles`): a regular file gets
/// 0600; a missing one is skipped; one with other hard links is left as
/// it is, its warning returned for the caller's step. `root` itself may
/// not be a link ([`RootLink::Refuse`]).
///
/// # Errors
///
/// The listing's error; `could not check file <path>: <cause>`; a
/// symlink (`configuration file <path> must not be a symlink`) or another
/// non-regular file (`configuration file <path> is not a regular file`);
/// a file that can't be opened, inspected or changed, or that changed
/// while it was opened (sb-go's words for each).
pub fn secure_existing_configs(root: &Path) -> anyhow::Result<Vec<String>> {
    secure_existing_with(root, || {})
}

/// [`secure_existing_configs`] with `between` run once the root is
/// listed, before any config file is secured (a test's seam for a swap
/// there).
fn secure_existing_with(root: &Path, between: impl FnOnce()) -> anyhow::Result<Vec<String>> {
    let Some((held, found)) = defaults(root, RootLink::Refuse)? else {
        return Ok(Vec::new());
    };
    between();
    let mut skipped = Vec::new();
    for entry in found {
        if let Some(found) = look(&held, &entry)? {
            skipped.extend(secure(&held, &entry, &found)?);
        }
    }
    Ok(skipped)
}

/// `entry`'s default opened beneath the `defaults` handle ([`READ`]) and
/// checked to be a regular file with no other hard links (`fstat`): a
/// link there is refused, never followed (root would copy what it points
/// at); a hard link to a file elsewhere is refused for the same reason;
/// and a FIFO or a device is never read.
///
/// # Errors
///
/// `default configuration file <path> must not be a symlink`, `...
/// is not a regular file`, `... has other hard links`, or `error opening
/// source file <path>: <cause>`.
fn open_default(held: &Held, entry: &Entry) -> anyhow::Result<File> {
    let shown = entry.default.display();
    let source =
        match rustix::fs::openat(&held.defaults, entry.name.as_os_str(), READ, Mode::empty()) {
            Err(Errno::LOOP) => {
                return Err(anyhow!(
                    "default configuration file {shown} must not be a symlink"
                ));
            }
            opened => opened
                .map_err(|err| failed("error opening source file", &entry.default)(err.into()))?,
        };
    let kind = rustix::fs::fstat(&source)
        .map_err(|err| failed("error opening source file", &entry.default)(err.into()))?;
    if FileType::from_raw_mode(kind.st_mode) != FileType::RegularFile {
        return Err(anyhow!(
            "default configuration file {shown} is not a regular file"
        ));
    }
    if kind.st_nlink != 1 {
        return Err(anyhow!(
            "default configuration file {shown} has other hard links"
        ));
    }
    Ok(File::from(source))
}

/// `source` copied to `entry`'s new config file, created exclusively with
/// 0600 beneath the root's handle, so an existing file or link is never
/// followed and the copy is never readable by others (`O_CREAT | O_EXCL |
/// O_NOFOLLOW`), then synced; a copy that fails is removed (`unlinkat`).
fn copy(mut source: File, held: &Held, entry: &Entry) -> anyhow::Result<()> {
    let config = &entry.config;
    let mut target = rustix::fs::openat(
        &held.root,
        entry.stem.as_os_str(),
        CREATE,
        Mode::from_raw_mode(0o600),
    )
    .map(File::from)
    .map_err(|err| failed("error creating destination file", config)(err.into()))?;
    let written = io::copy(&mut source, &mut target)
        .map_err(|err| {
            let what = format!("error copying file {} to", entry.default.display());
            failed(&what, config)(err)
        })
        .and_then(|_| {
            target
                .sync_all()
                .map_err(failed("error syncing destination file", config))
        });
    if written.is_err() {
        drop(target);
        let _ = rustix::fs::unlinkat(&held.root, entry.stem.as_os_str(), AtFlags::empty());
    }
    written
}

/// sb-go's error for a file operation: `<what> <path>: <cause>`.
fn failed(what: &str, path: &Path) -> impl FnOnce(io::Error) -> anyhow::Error {
    let what = format!("{what} {}", path.display());
    move |err| anyhow!("{what}: {err}")
}

/// `entry`'s config file, as `found` by `lstat` beneath the root's
/// handle ([`look`]), given 0600: a regular file only, through a handle
/// opened beneath the root's without following a link (and without
/// blocking on a FIFO swapped in, [`READ`]) and checked to be the file
/// `lstat` saw (`fchmod` on it: std's `File::set_permissions`,
/// <https://doc.rust-lang.org/1.100.1/std/fs/struct.File.html#method.set_permissions>).
/// A file with other hard links keeps its mode, which its other names
/// share: the warning that says so is returned (and logged), not an
/// error, as a user's own hard-linked config is no fault.
fn secure(held: &Held, entry: &Entry, found: &rustix::fs::Stat) -> anyhow::Result<Option<String>> {
    let config = &entry.config;
    let shown = config.display();
    match FileType::from_raw_mode(found.st_mode) {
        FileType::Symlink => {
            return Err(anyhow!("configuration file {shown} must not be a symlink"));
        }
        FileType::RegularFile => {}
        _ => return Err(anyhow!("configuration file {shown} is not a regular file")),
    }
    let file = rustix::fs::openat(&held.root, entry.stem.as_os_str(), READ, Mode::empty())
        .map(File::from)
        .map_err(|err| failed("error opening configuration file", config)(err.into()))?;
    let opened = rustix::fs::fstat(&file)
        .map_err(|err| failed("error inspecting configuration file", config)(err.into()))?;
    if (opened.st_dev, opened.st_ino) != (found.st_dev, found.st_ino) {
        return Err(anyhow!(
            "configuration file {shown} changed while it was being opened"
        ));
    }
    if opened.st_nlink != 1 {
        tracing::warn!(path = %shown, "left a configuration file with other hard links as it is");
        return Ok(Some(format!(
            "Skipped configuration file {shown}: it has other hard links, so its permissions are left as they are"
        )));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(failed("error securing configuration file", config))?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root with `defaults/<name>` holding `text`, listed: its handles
    /// and the one entry.
    fn listed(dir: &Path, name: &str, text: &str) -> (PathBuf, Held, Entry) {
        let root = dir.join("saltbox");
        std::fs::create_dir_all(root.join("defaults")).expect("defaults");
        std::fs::write(root.join("defaults").join(name), text).expect("default");
        let (held, mut found) = defaults(&root, RootLink::Refuse)
            .expect("listed")
            .expect("a root");
        assert_eq!(found.len(), 1);
        let entry = found.remove(0);
        (root, held, entry)
    }

    /// A link planted at the destination after the `lstat` (sb-go's
    /// `TestCopyConfigFileRejectsExistingSymlink`): the exclusive create
    /// refuses it, and its target is untouched.
    #[test]
    fn a_copy_never_follows_a_planted_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, held, entry) = listed(dir.path(), "accounts.yml.default", "user: seed\n");
        let target = dir.path().join("target");
        std::fs::write(&target, "kept\n").expect("target");
        let config = root.join("accounts.yml");
        std::os::unix::fs::symlink(&target, &config).expect("link");
        let source = open_default(&held, &entry).expect("default");
        let err = copy(source, &held, &entry).expect_err("refused");
        assert!(
            err.to_string().starts_with(&format!(
                "error creating destination file {}: ",
                config.display()
            )),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&target).expect("target"), "kept\n");
    }

    /// The root swapped for a link to another folder after it was listed:
    /// the files secured are the listed root's, and a file of the same
    /// name in the link's target keeps its mode.
    #[test]
    fn a_root_swapped_after_its_listing_is_not_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("saltbox");
        let listed = dir.path().join("listed");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join("defaults")).expect("defaults");
        std::fs::create_dir_all(&elsewhere).expect("elsewhere");
        std::fs::write(root.join("defaults/settings.yml.default"), "d\n").expect("default");
        for folder in [&root, &elsewhere] {
            let path = folder.join("settings.yml");
            std::fs::write(&path, "x\n").expect("settings");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        secure_existing_with(&root, || {
            std::fs::rename(&root, &listed).expect("move away");
            std::os::unix::fs::symlink(&elsewhere, &root).expect("swap in a link");
        })
        .expect("secured");
        let mode =
            |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&elsewhere.join("settings.yml")), 0o644);
        assert_eq!(mode(&listed.join("settings.yml")), 0o600);
    }

    /// A default that can't be read leaves no copy behind; one that
    /// can't be opened names it.
    #[test]
    fn a_failed_copy_leaves_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, held, entry) = listed(dir.path(), "settings.yml.default", "default\n");
        let config = root.join("settings.yml");
        // A directory opens, then fails the read.
        let unreadable = File::open(dir.path()).expect("a directory");
        let err = copy(unreadable, &held, &entry).expect_err("read fails");
        assert!(
            err.to_string().starts_with(&format!(
                "error copying file {} to {}: ",
                entry.default.display(),
                config.display()
            )),
            "{err}"
        );
        assert!(std::fs::symlink_metadata(&config).is_err());
        std::fs::remove_file(&entry.default).expect("gone");
        let err = open_default(&held, &entry).expect_err("no source");
        assert!(
            err.to_string().starts_with(&format!(
                "error opening source file {}: ",
                entry.default.display()
            )),
            "{err}"
        );
        assert!(std::fs::symlink_metadata(&config).is_err());
    }

    /// A regular file where the root should be fails with `Not a directory`,
    /// never the symlink refusal.
    #[test]
    fn a_regular_file_root_with_refuse_reports_not_a_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, "x").expect("write");
        let err = defaults(&file, RootLink::Refuse).expect_err("not a dir");
        assert_eq!(
            err.to_string(),
            "error listing default config files: Not a directory (os error 20)"
        );
    }

    /// A symlinked root passed with a trailing slash is still refused.
    #[test]
    fn a_linked_root_with_trailing_slash_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        std::fs::create_dir_all(target.join("defaults")).expect("defaults");
        let link = dir.path().join("saltbox");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        let with_slash = PathBuf::from(format!("{}/", link.display()));
        let err = defaults(&with_slash, RootLink::Refuse).expect_err("refused");
        assert_eq!(
            err.to_string(),
            format!(
                "error listing default config files: {} must not be a symlink",
                link.display()
            )
        );
    }
}
