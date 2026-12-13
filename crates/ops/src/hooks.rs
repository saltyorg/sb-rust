//! The old Git hooks' cleanup (ops spec, decision 53 as amended
//! 2026-12-13, difference 82): sb-go's setup and gha ran Saltbox's
//! `bin/git/init-hooks`
//! (<https://github.com/saltyorg/Saltbox/blob/master/bin/git/init-hooks>),
//! which links each of its hook names in the Saltbox checkout's
//! `.git/hooks` to `<root>/bin/git/hooks-wrapper` (the root as `git
//! rev-parse --show-toplevel` printed it), after moving a regular file
//! already there to `<name>.local`. Saltbox drops its hooks, so `update`
//! and `setup` remove exactly those links and put each moved hook back.

use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use sb_cli_core::exit::escaped;
use sb_term_ui::Step;

/// The names `init-hooks` links (its `HOOK_NAMES`, in its order): the
/// only ones it moved to `<name>.local`.
const HOOK_NAMES: [&str; 16] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-receive",
    "update",
    "post-receive",
    "post-update",
    "pre-auto-gc",
    "pre-push",
];

/// The cause shown for `.git` or `.git/hooks` found to be a symlink.
const A_SYMLINK: &str = "a symlink, left alone";

/// What the cleanup changed, or couldn't, in `.git/hooks`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Cleaned {
    /// One of the script's links, removed.
    Removed(String),
    /// `<name>.local` moved back to `<name>`.
    Restored(String),
    /// `<name>.local` left where it is: `<name>` exists, not the
    /// script's link.
    Kept(String),
    /// A removal, a move or a read that failed: the path in the root
    /// (`.git`, `.git/hooks`, `.git/hooks/<name>`), and why.
    Failed { path: String, cause: String },
}

/// The cleanup of the Saltbox checkout at `root`, synchronous (a handful
/// of syscalls), on directory handles: the Saltbox user owns the
/// checkout and root runs this, so nothing below the root is followed
/// or reached by path again (as the sources.list.d cleanup and config's
/// default copy work). `.git`, then `hooks`, opened with `O_DIRECTORY |
/// O_NOFOLLOW` (rustix's `openat`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>); either
/// missing, or `.git` a file (a linked worktree's), is nothing to clean;
/// either a symlink is one warning, nothing touched. Then each entry of
/// the hooks handle (`Dir::read_from`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html#method.read_from>)
/// that is a symlink (`statat` with `AT_SYMLINK_NOFOLLOW`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.statat.html>) whose target
/// (`readlinkat`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.readlinkat.html>) is exactly
/// `<root>/bin/git/hooks-wrapper`, the root as given or canonicalised
/// (git printed the real path), is unlinked from the handle (`unlinkat`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.unlinkat.html>), in name
/// order. Only when one was, each script name whose `<name>.local` is a
/// regular file is moved back ([`restore`]). So a second run, or a host
/// the script never ran on, changes nothing. Git runs hooks from
/// `$GIT_DIR/hooks` unless `core.hooksPath` moves them
/// (<https://git-scm.com/docs/githooks>); the script wrote to
/// `.git/hooks` whatever that setting, and so does this.
pub(crate) fn clean(root: &Path) -> Vec<Cleaned> {
    let hooks = match open_hooks(root) {
        Ok(Some(hooks)) => hooks,
        Ok(None) => return Vec::new(),
        Err(cleaned) => return vec![cleaned],
    };
    let wrapper = Path::new("bin").join("git").join("hooks-wrapper");
    let mut targets = vec![root.join(&wrapper)];
    if let Ok(real) = std::fs::canonicalize(root) {
        targets.push(real.join(&wrapper));
    }
    let names = match listed(&hooks) {
        Ok(names) => names,
        Err(errno) => return vec![failed(".git/hooks", errno)],
    };
    let links: Vec<CString> = names
        .into_iter()
        .filter(|name| links_to(&hooks, name, &targets))
        .collect();
    let mut cleaned = Vec::new();
    for name in &links {
        let shown = name.to_string_lossy().into_owned();
        cleaned.push(
            match rustix::fs::unlinkat(&hooks, name.as_c_str(), AtFlags::empty()) {
                Ok(()) => Cleaned::Removed(shown),
                Err(errno) => failed(&format!(".git/hooks/{shown}"), errno),
            },
        );
    }
    if links.is_empty() {
        return cleaned;
    }
    for name in HOOK_NAMES {
        let local = format!("{name}.local");
        let regular = rustix::fs::statat(&hooks, local.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile);
        if regular {
            cleaned.push(restore(&hooks, name));
        }
    }
    cleaned
}

/// Opening the root: a directory, not kept across an exec. Constants,
/// as config's defaults' flags.
const ROOT_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// Opening a directory below the root: never a final symlink.
const BELOW_FLAGS: OFlags = ROOT_FLAGS.union(OFlags::NOFOLLOW);

/// `<root>/.git/hooks`'s handle, `.git` and `hooks` each opened without
/// following (the root itself as configured, a link to it followed);
/// `None` when there is nothing to clean.
///
/// # Errors
///
/// [`Cleaned::Failed`]: `.git` or `hooks` a symlink, or another error
/// opening one.
fn open_hooks(root: &Path) -> Result<Option<OwnedFd>, Cleaned> {
    let root = match rustix::fs::open(root, ROOT_FLAGS, Mode::empty()) {
        Ok(root) => root,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(None),
        Err(errno) => return Err(failed(".git", errno)),
    };
    let Some(git) = open_below(&root, ".git", ".git")? else {
        return Ok(None);
    };
    open_below(&git, "hooks", ".git/hooks")
}

/// `name` in `parent` (`path` in the root) opened as a directory without
/// following; `None` when it is missing or not a directory. Linux gives
/// `ENOTDIR` (or `ELOOP`) for a symlink under `O_DIRECTORY | O_NOFOLLOW`,
/// as for a file, so the entry is `lstat`ed to tell them apart.
///
/// # Errors
///
/// [`Cleaned::Failed`]: a symlink, or another error opening it.
fn open_below(parent: &OwnedFd, name: &str, path: &str) -> Result<Option<OwnedFd>, Cleaned> {
    match rustix::fs::openat(parent, name, BELOW_FLAGS, Mode::empty()) {
        Ok(dir) => Ok(Some(dir)),
        Err(Errno::NOENT) => Ok(None),
        Err(Errno::NOTDIR | Errno::LOOP) => {
            let link = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Symlink);
            if link {
                Err(Cleaned::Failed {
                    path: path.to_owned(),
                    cause: A_SYMLINK.to_owned(),
                })
            } else {
                Ok(None)
            }
        }
        Err(errno) => Err(failed(path, errno)),
    }
}

/// The names in `dir`, sorted, `.` and `..` left out.
fn listed(dir: &OwnedFd) -> Result<Vec<CString>, Errno> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(dir)? {
        let name = entry?.file_name().to_owned();
        if !matches!(name.as_bytes(), b"." | b"..") {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Whether `name` in `dir` is a symlink whose target is one of `targets`.
fn links_to(dir: &OwnedFd, name: &CString, targets: &[PathBuf]) -> bool {
    let link = rustix::fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Symlink);
    link && rustix::fs::readlinkat(dir, name.as_c_str(), Vec::new()).is_ok_and(|target| {
        let target = Path::new(OsStr::from_bytes(target.as_bytes()));
        targets.iter().any(|ours| ours == target)
    })
}

/// `<name>.local` moved back to `<name>` in `hooks`: linked to the new
/// name (`linkat`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.linkat.html>), which never
/// replaces an entry there (`EEXIST`: [`Cleaned::Kept`]), then unlinked.
/// Why not a rename with `RENAME_NOREPLACE`: `linkat` refuses to replace
/// on every local filesystem, where `renameat2`'s flag doesn't (ZFS
/// before 2.2), as config's default copy decides.
fn restore(hooks: &OwnedFd, name: &str) -> Cleaned {
    let local = format!("{name}.local");
    match rustix::fs::linkat(hooks, local.as_str(), hooks, name, AtFlags::empty()) {
        Ok(()) => match rustix::fs::unlinkat(hooks, local.as_str(), AtFlags::empty()) {
            Ok(()) => Cleaned::Restored(name.to_owned()),
            Err(errno) => failed(&format!(".git/hooks/{local}"), errno),
        },
        Err(Errno::EXIST) => Cleaned::Kept(name.to_owned()),
        Err(errno) => failed(&format!(".git/hooks/{local}"), errno),
    }
}

fn failed(path: &str, errno: Errno) -> Cleaned {
    Cleaned::Failed {
        path: path.to_owned(),
        cause: io::Error::from(errno).to_string(),
    }
}

/// [`clean`] of the Saltbox checkout at `root`, each change a notice of
/// `step` (and so a run-log line, term-ui decision 14): `Saltbox:
/// Removed old Git hook link .git/hooks/<name>`, `Saltbox: Restored
/// .git/hooks/<name> from <name>.local`, and the warnings `Saltbox: Kept
/// .git/hooks/<name>.local: .git/hooks/<name> exists` and `Saltbox:
/// Couldn't clean up <path>: <cause>` (a failure doesn't stop the
/// command). Nothing to clean, no notice.
pub(crate) fn clean_under(step: &mut Step, root: &Path) {
    for cleaned in clean(root) {
        match cleaned {
            Cleaned::Removed(name) => step.info(format!(
                "Saltbox: Removed old Git hook link .git/hooks/{}",
                escaped(&name)
            )),
            Cleaned::Restored(name) => step.info(format!(
                "Saltbox: Restored .git/hooks/{name} from {name}.local"
            )),
            Cleaned::Kept(name) => step.warn(format!(
                "Saltbox: Kept .git/hooks/{name}.local: .git/hooks/{name} exists"
            )),
            Cleaned::Failed { path, cause } => step.warn(format!(
                "Saltbox: Couldn't clean up {}: {}",
                escaped(&path),
                escaped(&cause)
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::*;

    /// A Saltbox root with an empty `.git/hooks`; the root and the hooks
    /// directory.
    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let hooks = dir.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks).expect("hooks");
        (dir, hooks)
    }

    /// The script's link for `name`, to `root`'s wrapper.
    fn ours(root: &Path, hooks: &Path, name: &str) {
        symlink(root.join("bin/git/hooks-wrapper"), hooks.join(name)).expect("link");
    }

    /// `.git/hooks`' names, sorted.
    fn listed(hooks: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(hooks)
            .expect("read")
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

    /// The script's links go (dangling or not), and only they: a link to
    /// another target, a link to a wrapper in another root, a regular
    /// file and git's samples stay; a moved hook is renamed back, and one
    /// whose name is taken is kept, warned about. A second run changes
    /// nothing.
    #[test]
    fn only_the_scripts_links_go_and_moved_hooks_come_back() {
        let (dir, hooks) = root();
        let root = dir.path();
        for name in ["commit-msg", "post-merge", "pre-commit", "pre-push"] {
            ours(root, &hooks, name);
        }
        std::fs::write(hooks.join("pre-commit.local"), "#!/bin/sh\n").expect("moved");
        // Foreign: another target, and the wrapper of another root.
        symlink("invented-hook", hooks.join("post-checkout")).expect("link");
        symlink("/elsewhere/bin/git/hooks-wrapper", hooks.join("pre-rebase")).expect("link");
        // The user's own hook in place again, its old one moved aside.
        std::fs::write(hooks.join("update"), "#!/bin/sh\n").expect("user's");
        std::fs::write(hooks.join("update.local"), "#!/bin/sh\n").expect("moved");
        std::fs::write(hooks.join("pre-commit.sample"), "#!/bin/sh\n").expect("sample");
        assert_eq!(
            clean(root),
            [
                Cleaned::Removed("commit-msg".to_owned()),
                Cleaned::Removed("post-merge".to_owned()),
                Cleaned::Removed("pre-commit".to_owned()),
                Cleaned::Removed("pre-push".to_owned()),
                Cleaned::Restored("pre-commit".to_owned()),
                Cleaned::Kept("update".to_owned()),
            ]
        );
        assert_eq!(
            listed(&hooks),
            [
                "post-checkout",
                "pre-commit",
                "pre-commit.sample",
                "pre-rebase",
                "update",
                "update.local"
            ]
        );
        assert!(
            std::fs::symlink_metadata(hooks.join("pre-commit"))
                .expect("restored")
                .is_file()
        );
        assert_eq!(clean(root), []);
    }

    /// No link of the script's: nothing changes, a `.local` file
    /// included; no `.git/hooks`, or none at all, is nothing to clean.
    #[test]
    fn without_the_scripts_links_nothing_changes() {
        let (dir, hooks) = root();
        std::fs::write(hooks.join("pre-commit.local"), "#!/bin/sh\n").expect("local");
        assert_eq!(clean(dir.path()), []);
        assert_eq!(listed(&hooks), ["pre-commit.local"]);
        let bare = tempfile::tempdir().expect("tempdir");
        assert_eq!(clean(bare.path()), []);
        std::fs::write(bare.path().join(".git"), "gitdir: elsewhere\n").expect(".git file");
        assert_eq!(clean(bare.path()), []);
    }

    /// The root reached through a symlink: links to the real path (as
    /// git's `--show-toplevel` prints it) and to the path as given both
    /// count; a `.local` that is itself a link isn't renamed.
    #[test]
    fn links_to_the_canonical_root_count_too() {
        let (dir, hooks) = root();
        let real = dir.path().canonicalize().expect("real");
        let outer = tempfile::tempdir().expect("tempdir");
        let given = outer.path().join("saltbox");
        symlink(&real, &given).expect("root link");
        ours(&real, &hooks, "pre-push");
        ours(&given, &hooks, "post-merge");
        symlink("invented-hook", hooks.join("pre-push.local")).expect("local link");
        assert_eq!(
            clean(&given),
            [
                Cleaned::Removed("post-merge".to_owned()),
                Cleaned::Removed("pre-push".to_owned()),
            ]
        );
        assert_eq!(listed(&hooks), ["pre-push.local"]);
    }

    /// `.git/hooks` or `.git` a symlink: one warning, nothing followed,
    /// the script's link behind it left as it is.
    #[test]
    fn a_symlinked_hooks_directory_or_git_directory_is_left_alone() {
        let (dir, hooks) = root();
        let root = dir.path();
        let elsewhere = tempfile::tempdir().expect("tempdir");
        let real = elsewhere.path().join("hooks");
        std::fs::create_dir(&real).expect("real hooks");
        ours(root, &real, "pre-push");
        std::fs::remove_dir(&hooks).expect("empty");
        symlink(&real, &hooks).expect("hooks link");
        let warned = |path: &str| {
            vec![Cleaned::Failed {
                path: path.to_owned(),
                cause: A_SYMLINK.to_owned(),
            }]
        };
        assert_eq!(clean(root), warned(".git/hooks"));
        assert_eq!(listed(&real), ["pre-push"]);
        let git = elsewhere.path().join("git");
        std::fs::create_dir(&git).expect("git");
        std::fs::remove_file(&hooks).expect("hooks link");
        std::fs::remove_dir(root.join(".git")).expect("empty .git");
        std::fs::rename(&real, git.join("hooks")).expect("move");
        symlink(&git, root.join(".git")).expect(".git link");
        assert_eq!(clean(root), warned(".git"));
        assert_eq!(listed(&git.join("hooks")), ["pre-push"]);
    }
}
