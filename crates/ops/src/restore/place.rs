//! Where a restored file goes (ops spec, "Placement"; decision 9): every
//! file at the Saltbox root's top level, root-owned, mode 0600, an
//! existing one overwritten without a backup, as sb-go leaves them
//! (cmd/restore.go, `moveFile(..., 0600)`). sb's means: the root is
//! opened once, never through a link, and each plaintext goes to a
//! temporary file in it and is renamed over its name, all relative to
//! that descriptor, so a link at the root or at the name is never
//! followed, and a reader sees the old file or the new one.

use std::ffi::CString;
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};

/// The files the restore service keeps, in sb-go's order (cmd/restore.go,
/// `validateAndRestore`).
pub const FILES: [&str; 9] = [
    "accounts.yml",
    "adv_settings.yml",
    "backup_config.yml",
    "hetzner_vlan.yml",
    "localhost.yml",
    "motd.yml",
    "providers.yml",
    "rclone.conf",
    "settings.yml",
];

/// The Saltbox root's mode when restore creates it (sb-go's
/// `os.MkdirAll(dir, 0755)`).
const ROOT_MODE: u32 = 0o755;

/// Write `plaintext` as `<root>/<file>`, `file` one of [`FILES`].
///
/// - `root` is created, with its missing parents, when it doesn't exist,
///   and set to 0755 (restore normally runs after setup made it).
/// - `root` is then opened once with `O_DIRECTORY | O_NOFOLLOW`: a link
///   there (one swapped in for the Saltbox root) is refused, so root's
///   0600 files can't be redirected through it. Everything below goes
///   relative to that descriptor (rustix's `openat`, `renameat`;
///   <https://docs.rs/rustix/1.1.6/rustix/fs/fn.renameat.html>). tempfile
///   works by path only, so it isn't used here.
/// - The plaintext goes to a new file in it (`O_CREAT | O_EXCL |
///   O_NOFOLLOW`, an unpredictable `.sb-restore-*` name, as tempfile's,
///   from fastrand; set to 0600), is synced, and is renamed over
///   `<file>`: a link at the name is replaced, its target untouched; an
///   existing file is overwritten. The file is root's as sb runs as root;
///   no chown. The root is synced after the rename, so the new name
///   survives a power cut.
/// - On any failure the temporary file is removed ([`Staged`]'s drop).
///
/// # Errors
///
/// `InvalidInput` for a name not in [`FILES`] (nothing is written); the
/// root's open error, naming it (a link included); or the I/O error of
/// creating the root, writing, syncing or renaming.
/// A signal's forced exit (cli-core's second signal) or SIGKILL during the
/// write can leave a `.sb-restore-*` file (0600, root's) in the root.
pub fn place(root: &Path, file: &str, plaintext: &[u8]) -> io::Result<()> {
    if !FILES.contains(&file) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a restore file: {file}"),
        ));
    }
    let root: PathBuf = root.components().collect();
    if let Some(parent) = root.parent()
        && !parent.as_os_str().is_empty()
    {
        DirBuilder::new()
            .recursive(true)
            .mode(ROOT_MODE)
            .create(parent)?;
    }
    let created = match DirBuilder::new().mode(ROOT_MODE).create(&root) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => false,
        Err(err) => return Err(err),
    };
    let dir = rustix::fs::open(
        &root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|errno| {
        io::Error::new(
            io::Error::from(errno).kind(),
            format!(
                "open {} (never through a link): {}",
                root.display(),
                io::Error::from(errno)
            ),
        )
    })?;
    if created {
        // The umask may have narrowed it; fchmod on the opened descriptor
        // never follows a link.
        rustix::fs::fchmod(&dir, Mode::from_raw_mode(ROOT_MODE))?;
    }
    let mut staged = Staged::create(dir.as_fd())?;
    staged.file.write_all(plaintext)?;
    staged.file.sync_all()?;
    rustix::fs::renameat(&dir, &staged.name, &dir, file)?;
    staged.renamed = true;
    // The rename reaches the disk with the directory.
    Ok(rustix::fs::fsync(&dir)?)
}

/// A temporary file in the root, removed on drop unless renamed.
struct Staged<'a> {
    dir: BorrowedFd<'a>,
    name: CString,
    file: fs::File,
    renamed: bool,
}

impl<'a> Staged<'a> {
    /// A new 0600 file under a fresh `.sb-restore-` name in `dir`; a name
    /// taken (`EEXIST`) is tried again with another, as tempfile does.
    fn create(dir: BorrowedFd<'a>) -> io::Result<Self> {
        const TRIES: usize = 64;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
        for _ in 0..TRIES {
            let random: String = std::iter::repeat_with(fastrand::alphanumeric)
                .take(10)
                .collect();
            let name = CString::new(format!(".sb-restore-{random}"))?;
            match rustix::fs::openat(dir, &name, flags, Mode::from_raw_mode(FILE_MODE)) {
                Ok(fd) => {
                    let file = fs::File::from(fd);
                    let staged = Staged {
                        dir,
                        name,
                        file,
                        renamed: false,
                    };
                    // 0600 whatever the umask, as sb-go's `moveFile(..., 0600)`
                    // sets it.
                    staged
                        .file
                        .set_permissions(Permissions::from_mode(FILE_MODE))?;
                    return Ok(staged);
                }
                Err(rustix::io::Errno::EXIST) => last = io::Error::from(rustix::io::Errno::EXIST),
                Err(errno) => return Err(errno.into()),
            }
        }
        Err(last)
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.renamed {
            // Best effort: the error path already has its error.
            let _ = rustix::fs::unlinkat(self.dir, &self.name, rustix::fs::AtFlags::empty());
        }
    }
}

/// A restored file's mode (sb-go's).
const FILE_MODE: u32 = 0o600;

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, symlink};

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).expect("metadata").mode() & 0o7777
    }

    /// The names left in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_lands_at_the_root_with_mode_0600() {
        let root = tempfile::tempdir().expect("root");
        place(root.path(), "settings.yml", b"a: 1\n").expect("placed");
        let path = root.path().join("settings.yml");
        assert_eq!(fs::read(&path).expect("read"), b"a: 1\n");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(
            names(root.path()),
            ["settings.yml"],
            "no temporary file left"
        );
    }

    #[test]
    fn a_missing_root_is_created_0755() {
        let parent = tempfile::tempdir().expect("parent");
        let root = parent.path().join("git/saltbox");
        place(&root, "accounts.yml", b"x").expect("placed");
        assert_eq!(mode(&root), 0o755);
        assert_eq!(fs::read(root.join("accounts.yml")).expect("read"), b"x");
    }

    /// An existing root keeps its mode: restore only sets it when it
    /// creates it.
    #[test]
    fn an_existing_root_keeps_its_mode() {
        let root = tempfile::tempdir().expect("root");
        fs::set_permissions(root.path(), Permissions::from_mode(0o750)).expect("chmod");
        place(root.path(), "motd.yml", b"x").expect("placed");
        assert_eq!(mode(root.path()), 0o750);
    }

    #[test]
    fn an_existing_file_is_overwritten() {
        let root = tempfile::tempdir().expect("root");
        let path = root.path().join("rclone.conf");
        fs::write(&path, "old").expect("old");
        fs::set_permissions(&path, Permissions::from_mode(0o644)).expect("chmod");
        place(root.path(), "rclone.conf", b"new").expect("placed");
        assert_eq!(fs::read(&path).expect("read"), b"new");
        assert_eq!(mode(&path), 0o600);
    }

    /// A link at the name is replaced by the file; what it pointed to is
    /// left as it was.
    #[test]
    fn a_link_at_the_name_is_replaced_not_followed() {
        let root = tempfile::tempdir().expect("root");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let target = elsewhere.path().join("target");
        fs::write(&target, "untouched").expect("target");
        let path = root.path().join("localhost.yml");
        symlink(&target, &path).expect("link");
        place(root.path(), "localhost.yml", b"restored").expect("placed");
        assert!(
            !fs::symlink_metadata(&path)
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&path).expect("read"), b"restored");
        assert_eq!(fs::read(&target).expect("target"), b"untouched");
    }

    /// A root that is a link (one swapped in for the Saltbox root) is
    /// refused: nothing is written through it, its target left as it was.
    #[test]
    fn a_root_that_is_a_link_is_refused() {
        let parent = tempfile::tempdir().expect("parent");
        let elsewhere = parent.path().join("elsewhere");
        fs::create_dir(&elsewhere).expect("elsewhere");
        let root = parent.path().join("saltbox");
        symlink(&elsewhere, &root).expect("link");
        let err = place(&root, "settings.yml", b"x").expect_err("refused");
        assert!(
            err.to_string()
                .starts_with(&format!("open {} (never through a link): ", root.display())),
            "{err}"
        );
        assert_eq!(names(&elsewhere), Vec::<String>::new());
        assert!(
            fs::symlink_metadata(&root)
                .expect("meta")
                .file_type()
                .is_symlink()
        );
    }

    /// A root that is a link (even with a trailing slash) is refused:
    /// nothing is written through it, and its target's mode stays untouched.
    #[test]
    fn a_root_that_is_a_link_with_trailing_slash_is_refused() {
        let parent = tempfile::tempdir().expect("parent");
        let elsewhere = parent.path().join("elsewhere");
        fs::create_dir(&elsewhere).expect("elsewhere");
        fs::set_permissions(&elsewhere, Permissions::from_mode(0o700)).expect("chmod");
        let link = parent.path().join("saltbox");
        symlink(&elsewhere, &link).expect("link");
        let with_slash = PathBuf::from(format!("{}/", link.display()));
        let err = place(&with_slash, "settings.yml", b"x").expect_err("refused");
        assert!(
            err.to_string()
                .starts_with(&format!("open {} (never through a link): ", link.display())),
            "{err}"
        );
        assert_eq!(mode(&elsewhere), 0o700);
        assert_eq!(names(&elsewhere), Vec::<String>::new());
    }

    /// A rename that fails (a directory at the name) leaves no temporary
    /// file behind, and the directory as it was.
    #[test]
    fn a_failed_placement_leaves_no_temporary_file() {
        let root = tempfile::tempdir().expect("root");
        fs::create_dir(root.path().join("providers.yml")).expect("dir");
        assert!(place(root.path(), "providers.yml", b"x").is_err());
        assert_eq!(names(root.path()), ["providers.yml"]);
        assert!(root.path().join("providers.yml").is_dir());
    }

    /// Only the service's files: a name outside the list, a path among
    /// them, writes nothing.
    #[test]
    fn only_the_restore_files_are_placed() {
        let root = tempfile::tempdir().expect("root");
        for name in ["../escape.yml", "sub/settings.yml", "other.yml", ""] {
            let err = place(root.path(), name, b"x").expect_err(name);
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{name}");
        }
        assert_eq!(names(root.path()), Vec::<String>::new());
    }

    /// sb-go's list and order.
    #[test]
    fn the_files_are_sb_gos_nine() {
        assert_eq!(
            FILES.join(" "),
            "accounts.yml adv_settings.yml backup_config.yml hetzner_vlan.yml localhost.yml \
             motd.yml providers.yml rclone.conf settings.yml"
        );
    }
}
