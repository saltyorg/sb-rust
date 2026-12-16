//! File ownership (host spec, "Ownership"; sb-go's host/ownership.go):
//! give paths, or whole trees, to the Saltbox user and its primary group.
//!
//! - [`ensure_owner`] changes each path itself;
//! - [`ensure_owner_recursive`] changes each root and everything under it.
//!
//! Both skip what isn't there: an empty or unknown user, a missing path or
//! root. A symlink is changed itself, never its target. The run log gets
//! one count of changed entries per root, never each path: a Saltbox
//! checkout holds thousands.

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use nix::unistd::User;
use rustix::fs::{self, AtFlags, Dir, FileType, Gid, Mode, OFlags, Stat, Uid};

/// A user's uid and primary gid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ids {
    uid: u32,
    gid: u32,
}

/// Why ownership couldn't be set, in sb-go's words.
///
/// The cause is part of the text only, not a `source` as well: the failure
/// block shows the whole chain, which would print it twice (as
/// [`crate::journal::UserLookupError`]).
#[derive(Debug, thiserror::Error)]
pub enum OwnerError {
    /// The user database couldn't be read.
    #[error("look up user {user}: {cause}")]
    Lookup { user: String, cause: io::Error },
    /// A path couldn't be inspected (`lstat`, or reading a directory in a
    /// walk).
    #[error("inspect ownership of {}: {cause}", path.display())]
    Inspect { path: PathBuf, cause: io::Error },
    /// `lchown` failed.
    #[error("set ownership of {}: {cause}", path.display())]
    Set { path: PathBuf, cause: io::Error },
    /// A recursive change failed on an entry under `root`.
    #[error("set recursive ownership of {}: {cause}", root.display())]
    Recursive {
        root: PathBuf,
        cause: Box<OwnerError>,
    },
}

/// Give each of `paths` to `user` and its primary group, without
/// descending into directories (sb-go's `EnsureForExistingUser`).
///
/// A path is changed only when its uid or gid differs. A missing path is
/// skipped, and an empty or unknown user skips everything. A symlink is
/// changed itself (`lchown`), never its target.
///
/// The user is looked up with nix's `User::from_name`, glibc's
/// `getpwnam_r` through NSS
/// (<https://docs.rs/nix/0.31.3/nix/unistd/struct.User.html#method.from_name>;
/// host spec, decision 2). It blocks, as an NSS lookup can: on a runtime,
/// run it under `spawn_blocking`.
///
/// # Errors
///
/// [`OwnerError::Lookup`] when the user database can't be read,
/// [`OwnerError::Inspect`] when a path can't be inspected for a reason
/// other than its absence, [`OwnerError::Set`] when `lchown` fails. The
/// first error ends the call.
pub fn ensure_owner<P: AsRef<Path>>(user: &str, paths: &[P]) -> Result<(), OwnerError> {
    let Some(ids) = ids_with(user, lookup)? else {
        skipped(user);
        return Ok(());
    };
    for path in paths {
        let path = path.as_ref();
        let changed = ensure_path(path, ids, &mut lchown)?;
        tracing::info!(path = %path.display(), changed, "ownership");
    }
    Ok(())
}

/// Give each of `roots`, and everything under it, to `user` and its
/// primary group (sb-go's `EnsureRecursiveForExistingUser`).
///
/// The walk follows no symlink, the root's included, as walkdir's with
/// `follow_links(false)` and `follow_root_links(false)` did (`Walk`):
/// a symlinked root changes only the link, as sb-go's `filepath.WalkDir`
/// does. A missing root is skipped, and an empty or unknown user skips
/// everything. An entry that vanishes during the walk is skipped and the
/// walk goes on; sb-go ended the whole walk there (host spec, difference
/// 11).
///
/// # Errors
///
/// [`OwnerError::Lookup`] when the user database can't be read;
/// [`OwnerError::Recursive`] around an entry that can't be inspected or
/// changed. The first error ends the call.
pub fn ensure_owner_recursive<P: AsRef<Path>>(user: &str, roots: &[P]) -> Result<(), OwnerError> {
    let Some(ids) = ids_with(user, lookup)? else {
        skipped(user);
        return Ok(());
    };
    for root in roots {
        let root = root.as_ref();
        let changed = ensure_tree(root, ids, &mut chown)?;
        tracing::info!(root = %root.display(), changed, "recursive ownership");
    }
    Ok(())
}

/// The run-log record for a call skipped because `user` is empty or
/// unknown: early in setup, before the user exists, that tells "nothing to
/// own yet" from "never asked".
fn skipped(user: &str) {
    tracing::info!(user, "ownership skipped: no such user");
}

/// The system's user lookup: `user`'s uid and primary gid, or `None` when
/// there's no such user.
fn lookup(user: &str) -> nix::Result<Option<Ids>> {
    User::from_name(user).map(|found| {
        found.map(|account| Ids {
            uid: account.uid.as_raw(),
            gid: account.gid.as_raw(),
        })
    })
}

/// std's `lchown`
/// (<https://doc.rust-lang.org/std/os/unix/fs/fn.lchown.html>), with both
/// ids.
fn lchown(path: &Path, ids: Ids) -> io::Result<()> {
    std::os::unix::fs::lchown(path, Some(ids.uid), Some(ids.gid))
}

/// `user`'s ids as `lookup` finds them: `None` for an empty or unknown
/// user (M-MOCKABLE-SYSCALLS: the tests inject the lookup).
///
/// glibc documents that some NSS backends report a missing user as an
/// error (`ENOENT`, `ESRCH`, `EBADF`, `EPERM`) rather than none; with the
/// files and systemd backends a Saltbox host uses, a missing user is
/// `Ok(None)`. UNVERIFIED for other backends, which fail here as sb-go's
/// lookup would on an unreadable database.
fn ids_with(
    user: &str,
    lookup: impl FnOnce(&str) -> nix::Result<Option<Ids>>,
) -> Result<Option<Ids>, OwnerError> {
    if user.is_empty() {
        return Ok(None);
    }
    lookup(user).map_err(|errno| OwnerError::Lookup {
        user: user.to_string(),
        cause: io::Error::from(errno),
    })
}

/// Change `path` itself when its ids differ from `ids`: whether it was
/// changed. A missing path is skipped.
fn ensure_path(
    path: &Path,
    ids: Ids,
    lchown: &mut impl FnMut(&Path, Ids) -> io::Result<()>,
) -> Result<bool, OwnerError> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(cause) if cause.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(cause) => {
            return Err(OwnerError::Inspect {
                path: path.to_path_buf(),
                cause,
            });
        }
    };
    if metadata.uid() == ids.uid && metadata.gid() == ids.gid {
        return Ok(false);
    }
    lchown(path, ids).map_err(|cause| OwnerError::Set {
        path: path.to_path_buf(),
        cause,
    })?;
    Ok(true)
}

/// Change `root` and everything under it whose ids differ from `ids`: the
/// count of entries changed. A missing root, and any entry that vanishes
/// mid-walk or whose directory is swapped for a link or something else
/// before its listing is opened ([`gone`]), is skipped.
fn ensure_tree(
    root: &Path,
    ids: Ids,
    chown: &mut impl FnMut(&Entry<'_>, Ids) -> io::Result<()>,
) -> Result<usize, OwnerError> {
    let wrap = |cause| OwnerError::Recursive {
        root: root.to_path_buf(),
        cause: Box::new(cause),
    };
    let mut changed = 0;
    let mut walk = Walk::new(root, MAX_OPEN);
    while let Some(found) = walk.next() {
        let found = match found {
            Ok(found) => found,
            Err(OwnerError::Inspect { path, cause }) if gone(&path, root, &cause) => continue,
            Err(failure) => return Err(wrap(failure)),
        };
        if found.stat.st_uid == ids.uid && found.stat.st_gid == ids.gid {
            continue;
        }
        match walk.change(&found, ids, chown) {
            Ok(()) => changed += 1,
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => {}
            Err(cause) => {
                let path = walk.path(&found);
                return Err(wrap(OwnerError::Set { path, cause }));
            }
        }
    }
    Ok(changed)
}

/// Whether a walk's `cause` for `path` means the entry is no longer there
/// as listed: removed (`ENOENT`), or, below `root`, a directory swapped
/// for a link (`ELOOP`, or `ENOTDIR` from `O_NOFOLLOW | O_DIRECTORY` on a
/// link at the last name) or for something that isn't a directory
/// (`ENOTDIR`) before its listing was opened. Nothing is followed either
/// way; the entry is skipped, as one that vanished, and the walk goes on.
/// The root keeps its errors: one below a file is refused as before.
fn gone(path: &Path, root: &Path, cause: &io::Error) -> bool {
    cause.kind() == io::ErrorKind::NotFound
        || (path != root
            && [rustix::io::Errno::LOOP, rustix::io::Errno::NOTDIR]
                .iter()
                .any(|errno| cause.raw_os_error() == Some(errno.raw_os_error())))
}

/// An entry a walk changes: its path, for the errors, and how it is
/// reached.
struct Entry<'a> {
    path: PathBuf,
    at: At<'a>,
}

/// How a walk reaches an entry to change it.
enum At<'a> {
    /// A root that isn't an open directory (a file, a link, one that
    /// couldn't be opened): by its path, as [`ensure_owner`] does.
    Path,
    /// The root directory, by the descriptor the walk holds.
    Root(BorrowedFd<'a>),
    /// An entry by its name in its directory's descriptor.
    Name(BorrowedFd<'a>, &'a CStr),
}

/// The walk's change of `entry` to `ids`, never through a link: rustix's
/// `chownat` with `AT_SYMLINK_NOFOLLOW` relative to the entry's open
/// directory
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.chownat.html>), `fchown`
/// for the root's descriptor
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.fchown.html>), std's
/// `lchown` for a root reached by its path.
fn chown(entry: &Entry<'_>, ids: Ids) -> io::Result<()> {
    let (uid, gid) = (Uid::from_raw(ids.uid), Gid::from_raw(ids.gid));
    match entry.at {
        At::Path => lchown(&entry.path, ids),
        At::Root(dir) => Ok(fs::fchown(dir, Some(uid), Some(gid))?),
        At::Name(dir, name) => Ok(fs::chownat(
            dir,
            name,
            Some(uid),
            Some(gid),
            AtFlags::SYMLINK_NOFOLLOW,
        )?),
    }
}

/// The most listings a walk keeps open at once.
///
/// Past it the oldest open one is read to its end and closed, as
/// walkdir's `max_open`
/// (<https://docs.rs/walkdir/2.5.0/walkdir/struct.WalkDir.html#method.max_open>),
/// whose 10 a venv's depth passes; 32 is more than any Saltbox tree
/// needs. The root's own descriptor, held for the whole walk, is one
/// more, and a directory's listing is opened while its parent's is still
/// open: at most two more.
const MAX_OPEN: usize = 32;

/// How a walk opens a directory: never through a link, which fails
/// (`ELOOP`, or `ENOTDIR` for what isn't a directory); never inherited by a
/// child.
const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The recursive walk of a root, by descriptor, never through a link.
///
/// It gives what walkdir 2.5 gave as `ensure_owner_recursive` used it
/// until 2026-11-20 (`follow_links(false)`, `follow_root_links(false)`),
/// entry for entry, in the same order, with the same errors: the root,
/// then depth first in the order the
/// directory lists, a directory's listing opened after the directory
/// itself is given (the root's before). No link is followed, the root's
/// included: a directory is descended into when its listed type says it
/// is one (its `lstat`'s when the listing doesn't say).
///
/// The walk holds descriptors, not paths: the root directory is opened
/// once, each directory under it is opened relative to its parent's
/// descriptor with `O_NOFOLLOW` and `O_DIRECTORY`, listed through that
/// descriptor (rustix's `Dir`), and each entry is inspected (`fstatat`)
/// and changed (`fchownat`) relative to it, never following a link. A
/// directory swapped for a link mid-walk is then never listed or changed
/// through the link, and a link swapped in above an entry is never
/// crossed. A listing closed to make room ([`MAX_OPEN`]) is opened again
/// from the root's descriptor with `openat2`, `RESOLVE_BENEATH` and
/// `RESOLVE_NO_SYMLINKS`, as cli-core's config read
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat2.html>); its
/// failure is one error naming that listing, which then ends. rustix's
/// `openat`
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>), `Dir`
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html>) and
/// `statat` (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.statat.html>),
/// as sb-config's session lock and python-env's verify open each name.
///
/// Why not walkdir: 2.5 lists and inspects each entry by its whole path
/// (walkdir 2.5.0, `src/dent.rs`). 3.1's `Cursor` walks by descriptor and
/// gives each entry's parent `Dir`, but past its `max_open` it closes a
/// listing and opens what comes below it again by path, through any link
/// swapped into it
/// (<https://docs.rs/walkdir/3.1.1/walkdir/cursor/struct.CursorBuilder.html#method.max_open>),
/// and without a limit it keeps a descriptor per level of the tree
/// (ADR-039).
struct Walk {
    /// Whether the root was given.
    started: bool,
    /// The root's path, which entries' paths are built from.
    root_path: PathBuf,
    /// The root directory, opened once, which a closed listing is opened
    /// again from.
    root_dir: Option<OwnedFd>,
    /// The listings being walked, the deepest last.
    stack: Vec<Listing>,
    /// The name of the directory given last, in the deepest listing,
    /// whose listing the next step opens.
    pending: Option<CString>,
    /// The most listings open at once.
    max_open: usize,
}

/// A directory being walked.
struct Listing {
    /// Its path: its entries' paths are built from it, only when needed
    /// (a directory to open again, an entry to change, an error to name).
    path: PathBuf,
    /// Its entries still to give.
    names: Names,
}

/// A directory's entries still to give, with its listed types.
enum Names {
    /// Read from its open descriptor.
    Open(Dir),
    /// Read to its end and closed to make room ([`MAX_OPEN`]); the
    /// descriptor it is opened again with, once it is the deepest again.
    Closed {
        rest: std::vec::IntoIter<Result<(CString, FileType), OwnerError>>,
        dir: Option<OwnedFd>,
    },
    /// The directory couldn't be opened: its error, given once.
    Failed(Option<OwnerError>),
}

impl Listing {
    /// The directory's descriptor, when it is open.
    fn dir(&self) -> Option<BorrowedFd<'_>> {
        match &self.names {
            Names::Open(dir) => dir.fd().ok(),
            Names::Closed { dir, .. } => dir.as_ref().map(AsFd::as_fd),
            Names::Failed(_) => None,
        }
    }

    /// Its remaining names read into memory and its descriptor closed.
    fn close(&mut self) {
        match &mut self.names {
            Names::Open(dir) => {
                let rest: Vec<_> = std::iter::from_fn(|| read_name(dir)).collect();
                self.names = Names::Closed {
                    rest: rest.into_iter(),
                    dir: None,
                };
            }
            Names::Closed { dir, .. } => *dir = None,
            Names::Failed(_) => {}
        }
    }
}

/// An entry the walk reached, its status not following a link.
struct Found {
    /// Its name in the deepest listing; `None` for the root.
    name: Option<CString>,
    stat: Stat,
}

/// `cause` for the entry at `path`.
fn inspect(path: PathBuf, cause: io::Error) -> OwnerError {
    OwnerError::Inspect { path, cause }
}

/// A listing's read error: walkdir's carries no path (`Error::from_io`),
/// so its text names none.
fn unread(cause: io::Error) -> OwnerError {
    inspect(PathBuf::new(), cause)
}

/// The next name `dir` lists, `.` and `..` left out, with its listed type.
fn read_name(dir: &mut Dir) -> Option<Result<(CString, FileType), OwnerError>> {
    loop {
        let entry = match dir.read()? {
            Ok(entry) => entry,
            Err(cause) => return Some(Err(unread(cause.into()))),
        };
        let name = entry.file_name();
        if name != c"." && name != c".." {
            return Some(Ok((name.to_owned(), entry.file_type())));
        }
    }
}

/// The directory `name` in `parent`, opened never through a link.
fn open_dir<P: rustix::path::Arg>(parent: BorrowedFd<'_>, name: P) -> io::Result<OwnedFd> {
    Ok(fs::openat(parent, name, DIRECTORY_FLAGS, Mode::empty())?)
}

/// The directory at `relative` under `root` (`root` itself when empty),
/// resolved beneath it and never through a link: `ELOOP`, or `ENOTDIR`
/// for a link at the last name (`O_NOFOLLOW | O_DIRECTORY`).
fn open_beneath(root: BorrowedFd<'_>, relative: &Path) -> io::Result<OwnedFd> {
    let relative = if relative.as_os_str().is_empty() {
        Path::new(".")
    } else {
        relative
    };
    let resolve = fs::ResolveFlags::BENEATH.union(fs::ResolveFlags::NO_SYMLINKS);
    Ok(fs::openat2(
        root,
        relative,
        DIRECTORY_FLAGS,
        Mode::empty(),
        resolve,
    )?)
}

impl Walk {
    /// The walk of `root`, at most `max_open` listings open (at least
    /// one, as walkdir's).
    fn new(root: &Path, max_open: usize) -> Self {
        Walk {
            started: false,
            root_path: root.components().collect(),
            root_dir: None,
            stack: Vec::new(),
            pending: None,
            max_open: max_open.max(1),
        }
    }

    /// `found`'s path: the root's, or its listing's joined with its name.
    fn path(&self, found: &Found) -> PathBuf {
        match &found.name {
            Some(name) => self.under(name),
            None => self.root_path.clone(),
        }
    }

    /// The path of `name` in the deepest listing.
    fn under(&self, name: &CStr) -> PathBuf {
        let dir = self
            .stack
            .last()
            .map_or(&self.root_path, |listing| &listing.path);
        dir.join(OsStr::from_bytes(name.to_bytes()))
    }

    /// The deepest listing's descriptor: open while its entries are given
    /// ([`Walk::reopen`]).
    fn deepest(&self) -> io::Result<BorrowedFd<'_>> {
        let dir = self.stack.last().and_then(Listing::dir);
        dir.ok_or_else(|| io::Error::other("the walk's directory is not open"))
    }

    /// `found`, the entry given last, changed to `ids` through `chown`.
    fn change(
        &self,
        found: &Found,
        ids: Ids,
        chown: &mut impl FnMut(&Entry<'_>, Ids) -> io::Result<()>,
    ) -> io::Result<()> {
        let path = self.path(found);
        let at = match &found.name {
            None => self
                .root_dir
                .as_ref()
                .map_or(At::Path, |dir| At::Root(dir.as_fd())),
            Some(name) => At::Name(self.deepest()?, name),
        };
        chown(&Entry { path, at }, ids)
    }

    /// Room for one more open listing: the oldest open one closed when
    /// `max_open` are.
    fn make_room(&mut self) {
        let open = self.stack.iter().filter(|listing| listing.dir().is_some());
        if open.count() >= self.max_open
            && let Some(oldest) = self
                .stack
                .iter_mut()
                .find(|listing| listing.dir().is_some())
        {
            oldest.close();
        }
    }

    /// The root given: its `lstat`, and its descriptor and listing when it
    /// is a directory.
    fn start(&mut self) -> Result<Found, OwnerError> {
        let root = self.root_path.clone();
        let stat = fs::lstat(&root).map_err(|cause| inspect(root.clone(), cause.into()))?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
            return Ok(Found { name: None, stat });
        }
        let opened = fs::open(&root, DIRECTORY_FLAGS, Mode::empty())
            .map_err(io::Error::from)
            .and_then(|dir| {
                let stat = fs::fstat(&dir)?;
                let listing = Dir::read_from(&dir)?;
                Ok((dir, stat, listing))
            });
        let (stat, names) = match opened {
            Ok((dir, opened, listing)) => {
                self.root_dir = Some(dir);
                (opened, Names::Open(listing))
            }
            Err(cause) => (stat, Names::Failed(Some(inspect(root.clone(), cause)))),
        };
        self.stack.push(Listing { path: root, names });
        Ok(Found { name: None, stat })
    }

    /// The listing of `name`, the directory given last, opened relative to
    /// its parent's descriptor and made the deepest.
    fn descend(&mut self, name: &CStr) {
        let path = self.under(name);
        let opened = self
            .deepest()
            .and_then(|parent| open_dir(parent, name))
            .and_then(|dir| Ok(Dir::new(dir)?));
        let names = match opened {
            Ok(listing) => {
                self.make_room();
                Names::Open(listing)
            }
            Err(cause) => Names::Failed(Some(inspect(path.clone(), cause))),
        };
        self.stack.push(Listing { path, names });
    }

    /// The deepest listing's descriptor opened again from the root's, the
    /// listing having been closed. The listings above it were closed
    /// before it (oldest first), so none is open and there is room. Its
    /// failure ends the listing: one error naming it, not one for each
    /// name still to give.
    fn reopen(&mut self) -> Result<(), OwnerError> {
        let Some(listing) = self.stack.last_mut() else {
            return Ok(());
        };
        let relative = listing.path.strip_prefix(&self.root_path);
        let opened = self
            .root_dir
            .as_ref()
            .ok_or_else(|| io::Error::other("the walk's root is not open"))
            .and_then(|root| open_beneath(root.as_fd(), relative.unwrap_or(&listing.path)));
        match (opened, &mut listing.names) {
            (Ok(opened), Names::Closed { dir, .. }) => {
                *dir = Some(opened);
                Ok(())
            }
            (Err(cause), names) => {
                *names = Names::Failed(None);
                Err(inspect(listing.path.clone(), cause))
            }
            (Ok(_), _) => Ok(()),
        }
    }

    /// `name`, listed as `listed` in the deepest listing, inspected
    /// relative to its directory.
    fn found(&mut self, name: CString, listed: FileType) -> Result<Found, OwnerError> {
        let stat = self
            .deepest()
            .and_then(|dir| Ok(fs::statat(dir, &*name, AtFlags::SYMLINK_NOFOLLOW)?))
            .map_err(|cause| inspect(self.under(&name), cause))?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        if listed == FileType::Directory
            || (listed == FileType::Unknown && kind == FileType::Directory)
        {
            self.pending = Some(name.clone());
        }
        Ok(Found {
            name: Some(name),
            stat,
        })
    }
}

impl Iterator for Walk {
    type Item = Result<Found, OwnerError>;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.started {
            self.started = true;
            return Some(self.start());
        }
        if let Some(name) = self.pending.take() {
            self.descend(&name);
        }
        loop {
            let (next, closed) = match &mut self.stack.last_mut()?.names {
                Names::Open(dir) => (read_name(dir), false),
                Names::Closed { rest, dir } => (rest.next(), dir.is_none()),
                Names::Failed(failure) => (failure.take().map(Err), false),
            };
            let Some(next) = next else {
                self.stack.pop();
                continue;
            };
            if closed && let Err(failure) = self.reopen() {
                return Some(Err(failure));
            }
            return Some(next.and_then(|(name, listed)| self.found(name, listed)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    /// Ids no file in a fresh temp tree has.
    const OTHER: Ids = Ids {
        uid: 1 << 30,
        gid: 1 << 30,
    };

    /// The ids `path` has now.
    fn ids_of(path: &Path) -> Ids {
        let metadata = path.symlink_metadata().expect("lstat");
        Ids {
            uid: metadata.uid(),
            gid: metadata.gid(),
        }
    }

    /// An `lchown` that records each path and changes nothing.
    fn recorder(seen: &RefCell<Vec<PathBuf>>) -> impl FnMut(&Path, Ids) -> io::Result<()> + '_ {
        |path, _| {
            seen.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
    }

    /// A walk's change that records each entry's path and changes nothing.
    fn tree_recorder(
        seen: &RefCell<Vec<PathBuf>>,
    ) -> impl FnMut(&Entry<'_>, Ids) -> io::Result<()> + '_ {
        |entry, _| {
            seen.borrow_mut().push(entry.path.clone());
            Ok(())
        }
    }

    #[test]
    fn an_empty_user_skips_without_a_lookup() {
        let found = ids_with("", |_| panic!("looked up")).expect("skipped");
        assert_eq!(found, None);
    }

    #[test]
    fn an_unknown_user_skips() {
        assert_eq!(
            ids_with("nobody-here", |_| Ok(None)).expect("skipped"),
            None
        );
    }

    #[test]
    fn a_known_user_gives_its_ids() {
        let ids = Ids { uid: 7, gid: 8 };
        assert_eq!(
            ids_with("saltbox", |_| Ok(Some(ids))).expect("ids"),
            Some(ids)
        );
    }

    #[test]
    fn a_failed_lookup_names_the_user() {
        let error = ids_with("seed", |_| Err(nix::errno::Errno::EIO)).expect_err("failed");
        assert_eq!(
            error.to_string(),
            "look up user seed: Input/output error (os error 5)"
        );
    }

    #[test]
    fn the_system_lookup_finds_root_and_misses_an_unknown_user() {
        assert_eq!(
            lookup("root").expect("lookup"),
            Some(Ids { uid: 0, gid: 0 })
        );
        assert_eq!(
            lookup("sb-rust-user-that-does-not-exist-7fcd24d1").expect("lookup"),
            None
        );
    }

    #[test]
    fn the_public_calls_skip_an_unknown_user() {
        let dir = tempfile::tempdir().expect("tempdir");
        let unknown = "sb-rust-user-that-does-not-exist-7fcd24d1";
        ensure_owner(unknown, &[dir.path()]).expect("skipped");
        ensure_owner_recursive(unknown, &[dir.path()]).expect("skipped");
        ensure_owner("", &[dir.path()]).expect("skipped");
        ensure_owner_recursive("", &[dir.path()]).expect("skipped");
    }

    #[test]
    fn the_public_calls_keep_the_current_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("file"), "x").expect("file");
        // The test's own user, by its passwd entry, on purpose: the name
        // sb would be given; a user with none fails here, saying so.
        let me = User::from_uid(nix::unistd::geteuid())
            .expect("lookup")
            .expect("current user");
        let before = ids_of(&dir.path().join("file"));
        ensure_owner(&me.name, &[dir.path()]).expect("owner");
        ensure_owner_recursive(&me.name, &[dir.path()]).expect("recursive");
        assert_eq!(ids_of(&dir.path().join("file")), before);
    }

    #[test]
    fn the_system_lchown_reports_a_missing_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let error = lchown(&dir.path().join("missing"), OTHER).expect_err("missing");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_path_with_other_ids_is_changed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = RefCell::new(Vec::new());
        let changed = ensure_path(dir.path(), OTHER, &mut recorder(&seen)).expect("owner");
        assert!(changed);
        assert_eq!(*seen.borrow(), [dir.path().to_path_buf()]);
    }

    #[test]
    fn a_path_with_the_same_ids_is_left() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = RefCell::new(Vec::new());
        let ids = ids_of(dir.path());
        let changed = ensure_path(dir.path(), ids, &mut recorder(&seen)).expect("owner");
        assert!(!changed);
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_path_differing_only_in_uid_or_gid_is_changed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ids = ids_of(dir.path());
        for differing in [
            Ids {
                uid: OTHER.uid,
                ..ids
            },
            Ids {
                gid: OTHER.gid,
                ..ids
            },
        ] {
            let seen = RefCell::new(Vec::new());
            assert!(ensure_path(dir.path(), differing, &mut recorder(&seen)).expect("owner"));
            assert_eq!(seen.borrow().len(), 1);
        }
    }

    #[test]
    fn a_missing_path_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = RefCell::new(Vec::new());
        let missing = dir.path().join("missing");
        assert!(!ensure_path(&missing, OTHER, &mut recorder(&seen)).expect("skipped"));
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_symlink_is_changed_itself_not_its_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        fs::write(&target, "x").expect("target");
        let link = dir.path().join("link");
        symlink(&target, &link).expect("link");
        let seen = RefCell::new(Vec::new());
        ensure_path(&link, OTHER, &mut recorder(&seen)).expect("owner");
        assert_eq!(*seen.borrow(), [link]);
    }

    #[test]
    fn a_dangling_symlink_is_changed_not_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let link = dir.path().join("link");
        symlink(dir.path().join("gone"), &link).expect("link");
        let seen = RefCell::new(Vec::new());
        assert!(ensure_path(&link, OTHER, &mut recorder(&seen)).expect("owner"));
    }

    #[test]
    fn an_uninspectable_path_names_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("file");
        fs::write(&file, "x").expect("file");
        let below = file.join("below");
        let seen = RefCell::new(Vec::new());
        let error = ensure_path(&below, OTHER, &mut recorder(&seen)).expect_err("failed");
        assert_eq!(
            error.to_string(),
            format!(
                "inspect ownership of {}: Not a directory (os error 20)",
                below.display()
            )
        );
    }

    #[test]
    fn a_failed_lchown_names_the_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let error = ensure_path(dir.path(), OTHER, &mut |_, _| {
            Err(io::Error::from_raw_os_error(1))
        })
        .expect_err("failed");
        assert_eq!(
            error.to_string(),
            format!(
                "set ownership of {}: Operation not permitted (os error 1)",
                dir.path().display()
            )
        );
    }

    #[test]
    fn a_tree_is_changed_entry_by_entry_and_counted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir(root.join("sub")).expect("sub");
        fs::write(root.join("sub/file"), "x").expect("file");
        fs::write(root.join("top"), "x").expect("top");
        let seen = RefCell::new(Vec::new());
        let changed = ensure_tree(root, OTHER, &mut tree_recorder(&seen)).expect("tree");
        assert_eq!(changed, 4);
        let mut seen = seen.into_inner();
        seen.sort();
        assert_eq!(
            seen,
            [
                root.to_path_buf(),
                root.join("sub"),
                root.join("sub/file"),
                root.join("top")
            ]
        );
    }

    #[test]
    fn a_tree_with_the_same_ids_changes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("file"), "x").expect("file");
        let seen = RefCell::new(Vec::new());
        let ids = ids_of(dir.path());
        let changed = ensure_tree(dir.path(), ids, &mut tree_recorder(&seen)).expect("tree");
        assert_eq!(changed, 0);
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_tree_entry_differing_only_in_uid_or_gid_is_changed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ids = ids_of(dir.path());
        for differing in [
            Ids {
                uid: OTHER.uid,
                ..ids
            },
            Ids {
                gid: OTHER.gid,
                ..ids
            },
        ] {
            let seen = RefCell::new(Vec::new());
            assert_eq!(
                ensure_tree(dir.path(), differing, &mut tree_recorder(&seen)).expect("tree"),
                1
            );
        }
    }

    #[test]
    fn a_tree_changes_a_symlink_not_its_target() {
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("target");
        fs::create_dir(&target).expect("target");
        fs::write(target.join("inner"), "x").expect("inner");
        let link = root.path().join("active");
        symlink(&target, &link).expect("link");
        let seen = RefCell::new(Vec::new());
        ensure_tree(root.path(), OTHER, &mut tree_recorder(&seen)).expect("tree");
        let seen = seen.into_inner();
        assert!(seen.contains(&root.path().to_path_buf()), "{seen:?}");
        assert!(seen.contains(&link), "{seen:?}");
        assert!(
            !seen.iter().any(|path| path.starts_with(outside.path())),
            "{seen:?}"
        );
    }

    #[test]
    fn a_symlinked_root_changes_only_the_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        fs::create_dir(&target).expect("target");
        fs::write(target.join("inner"), "x").expect("inner");
        let link = dir.path().join("link");
        symlink(&target, &link).expect("link");
        let seen = RefCell::new(Vec::new());
        assert_eq!(
            ensure_tree(&link, OTHER, &mut tree_recorder(&seen)).expect("tree"),
            1
        );
        assert_eq!(*seen.borrow(), [link]);
    }

    #[test]
    fn a_missing_root_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = RefCell::new(Vec::new());
        let missing = dir.path().join("missing");
        assert_eq!(
            ensure_tree(&missing, OTHER, &mut tree_recorder(&seen)).expect("skipped"),
            0
        );
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_directory_that_vanishes_mid_walk_is_skipped_and_the_walk_goes_on() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for sub in ["a", "b"] {
            fs::create_dir(root.join(sub)).expect("sub");
            fs::write(root.join(sub).join("file"), "x").expect("file");
        }
        let gone = root.join("a");
        let mut seen = Vec::new();
        // Removing `a` when it's changed, before Walk opens it: its
        // listing fails with ENOENT.
        let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            let path = entry.path.as_path();
            if path == gone {
                fs::remove_dir_all(path).expect("remove");
            }
            seen.push(path.to_path_buf());
            Ok(())
        })
        .expect("tree");
        seen.sort();
        assert_eq!(
            seen,
            [
                root.to_path_buf(),
                root.join("a"),
                root.join("b"),
                root.join("b/file")
            ]
        );
        assert_eq!(changed, 4);
    }

    #[test]
    fn an_entry_that_vanishes_before_lchown_is_skipped_uncounted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::write(root.join("gone"), "x").expect("gone");
        fs::write(root.join("kept"), "x").expect("kept");
        let mut seen = Vec::new();
        let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            let path = entry.path.as_path();
            if path.ends_with("gone") {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            seen.push(path.to_path_buf());
            Ok(())
        })
        .expect("tree");
        assert_eq!(changed, 2);
        seen.sort();
        assert_eq!(seen, [root.to_path_buf(), root.join("kept")]);
    }

    #[test]
    fn a_file_that_vanishes_before_its_lstat_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for name in ["one", "two"] {
            fs::write(root.join(name), "x").expect("file");
        }
        // The directory is listed in one read (two names), so whichever
        // file comes first removes the other after the listing, and the
        // other's lstat finds nothing. UNVERIFIED that every filesystem
        // lists both names in one getdents call; tmpfs and ext4 do.
        let mut seen = Vec::new();
        let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            let path = entry.path.as_path();
            if path != root {
                for name in ["one", "two"] {
                    let other = root.join(name);
                    if other != path {
                        fs::remove_file(other).ok();
                    }
                }
            }
            seen.push(path.to_path_buf());
            Ok(())
        })
        .expect("tree");
        assert_eq!(changed, 2, "{seen:?}");
    }

    #[test]
    fn an_uninspectable_root_nests_the_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("file");
        fs::write(&file, "x").expect("file");
        let below = file.join("below");
        let seen = RefCell::new(Vec::new());
        let error = ensure_tree(&below, OTHER, &mut tree_recorder(&seen)).expect_err("failed");
        assert_eq!(
            error.to_string(),
            format!(
                "set recursive ownership of {0}: inspect ownership of {0}: Not a directory (os error 20)",
                below.display()
            )
        );
    }

    #[test]
    fn a_failed_lchown_in_a_tree_nests_the_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::write(root.join("file"), "x").expect("file");
        let file = root.join("file");
        let error = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            let path = entry.path.as_path();
            if path == file {
                Err(io::Error::from_raw_os_error(1))
            } else {
                Ok(())
            }
        })
        .expect_err("failed");
        assert_eq!(
            error.to_string(),
            format!(
                "set recursive ownership of {}: set ownership of {}: Operation not permitted (os error 1)",
                root.display(),
                file.display()
            )
        );
    }

    /// What a walk gave: each entry's path under the root and its type
    /// (`d`, `f`, `l`: not following a link), or an error's text
    /// (`inspect ownership of <path>: <cause>`), the root's path in both
    /// as `ROOT`.
    type Walked = Vec<Result<(String, char), String>>;

    /// `path`'s record in [`Walked`], under `root`: a link, a directory
    /// or a file (walkdir 3 gives its own `Metadata`, rustix gives `FileType`).
    fn record(root: &Path, path: &Path, link: bool, dir: bool) -> (String, char) {
        let kind = if link {
            'l'
        } else if dir {
            'd'
        } else {
            'f'
        };
        let under = path.strip_prefix(root).expect("under the root");
        (format!("ROOT/{}", under.display()), kind)
    }

    /// `text` with `root`'s path as `ROOT`.
    fn rooted(root: &Path, text: &str) -> String {
        text.replace(&root.display().to_string(), "ROOT")
    }

    /// walkdir's walk as `ensure_tree` used it (2.5) until 2026-11-20
    /// (`follow_links(false)`, `follow_root_links(false)`, then each
    /// entry's `metadata`), its errors as walkdir's text, `after` called
    /// with each entry given. walkdir 3.1.1 gives the trees here what
    /// 2.5 gave: the same entries, order and errors.
    fn walkdir_reference(root: &Path, mut after: impl FnMut(&Path)) -> Walked {
        let mut walked = Vec::new();
        let walk = walkdir::WalkDir::new(root)
            .follow_links(false)
            .follow_root_links(false);
        for entry in walk {
            match entry.and_then(|entry| entry.metadata().map(|meta| (entry, meta))) {
                Ok((entry, metadata)) => {
                    let (link, dir) = (metadata.is_symlink(), metadata.is_dir());
                    walked.push(Ok(record(root, entry.path(), link, dir)));
                    after(entry.path());
                }
                Err(error) => {
                    let path = error.path().map_or_default(Path::to_path_buf);
                    let cause = error.into_io_error().expect("an I/O error");
                    let text = format!("inspect ownership of {}: {cause}", path.display());
                    walked.push(Err(rooted(root, &text)));
                }
            }
        }
        walked
    }

    /// [`Walk`] over `root`, as [`walkdir_reference`] records it.
    fn walked(root: &Path, max_open: usize, mut after: impl FnMut(&Path)) -> Walked {
        let mut walked = Vec::new();
        let mut walk = Walk::new(root, max_open);
        while let Some(found) = walk.next() {
            match found {
                Ok(found) => {
                    let path = walk.path(&found);
                    let kind = FileType::from_raw_mode(found.stat.st_mode);
                    walked.push(Ok(record(
                        root,
                        &path,
                        kind == FileType::Symlink,
                        kind == FileType::Directory,
                    )));
                    after(&path);
                }
                Err(error) => walked.push(Err(rooted(root, &error.to_string()))),
            }
        }
        walked
    }

    /// How many directories a chain under the tree goes down: more than
    /// [`MAX_OPEN`].
    const DEEP: usize = MAX_OPEN + 8;

    /// The entries [`varied_tree`] makes, the root's included: seven at
    /// the top, four under `a`, the chain's directories and its file.
    const TREE_ENTRIES: usize = 1 + 7 + 4 + DEEP + 1;

    /// A tree with a bit of everything under `root`: nested directories,
    /// files, an empty directory, symlinks to a directory, to a file and
    /// to nothing, and a chain [`DEEP`] directories deep.
    fn varied_tree(root: &Path) {
        fs::create_dir_all(root.join("a/sub")).expect("a/sub");
        for file in ["a/1", "a/2", "a/sub/x", "b"] {
            fs::write(root.join(file), "x").expect("file");
        }
        fs::create_dir(root.join("empty")).expect("empty");
        symlink(root.join("a"), root.join("link-dir")).expect("link-dir");
        symlink(root.join("b"), root.join("link-file")).expect("link-file");
        symlink(root.join("missing"), root.join("dangling")).expect("dangling");
        let mut deep = root.join("deep");
        for level in 0..DEEP {
            deep.push(format!("d{level}"));
        }
        fs::create_dir_all(&deep).expect("deep");
        fs::write(deep.join("bottom"), "x").expect("bottom");
    }

    #[test]
    fn the_walk_gives_what_walkdir_gave_in_its_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        fs::create_dir(&root).expect("root");
        varied_tree(&root);
        let reference = walkdir_reference(&root, |_| {});
        assert_eq!(reference.len(), TREE_ENTRIES, "{reference:#?}");
        assert!(reference.iter().all(Result::is_ok), "{reference:#?}");
        for max_open in [0, 1, 2, MAX_OPEN] {
            assert_eq!(
                walked(&root, max_open, |_| {}),
                reference,
                "max_open {max_open}"
            );
        }
    }

    #[test]
    fn the_walk_gives_what_walkdir_gave_for_odd_roots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        fs::create_dir(&target).expect("target");
        fs::write(target.join("inner"), "x").expect("inner");
        let file = dir.path().join("file");
        fs::write(&file, "x").expect("file");
        let link = dir.path().join("link");
        symlink(&target, &link).expect("link");
        for root in [
            link,
            file.clone(),
            dir.path().join("missing"),
            file.join("below"),
        ] {
            assert_eq!(
                walked(&root, MAX_OPEN, |_| {}),
                walkdir_reference(&root, |_| {}),
                "{}",
                root.display()
            );
        }
    }

    #[test]
    fn the_walk_keeps_at_most_max_open_listings_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        varied_tree(dir.path());
        for max_open in [1, 2, 3] {
            let mut walk = Walk::new(dir.path(), max_open);
            let mut given = 0;
            while let Some(found) = walk.next() {
                found.expect("found");
                given += 1;
                let open = walk
                    .stack
                    .iter()
                    .filter(|listing| listing.dir().is_some())
                    .count();
                assert!(open <= max_open, "{open} open of at most {max_open}");
            }
            assert_eq!(given, TREE_ENTRIES);
        }
    }

    /// Two directories in a fresh `root`, in the order the directory
    /// lists them.
    fn two_directories(root: &Path) -> [PathBuf; 2] {
        for name in ["p", "q"] {
            fs::create_dir(root.join(name)).expect("dir");
        }
        let listed: Vec<PathBuf> = fs::read_dir(root)
            .expect("list")
            .map(|entry| entry.expect("entry").path())
            .collect();
        listed.try_into().expect("two entries")
    }

    /// The `after` that makes `later`, listed as a directory, a file
    /// once `earlier` is given: its open then fails, `Not a directory`.
    fn replace_after(earlier: PathBuf, later: PathBuf) -> impl FnMut(&Path) {
        move |given| {
            if given == earlier {
                fs::remove_dir(&later).expect("remove");
                fs::write(&later, "x").expect("file");
            }
        }
    }

    #[test]
    fn a_directory_that_cannot_be_opened_fails_as_walkdirs_did() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ours, theirs) = (dir.path().join("ours"), dir.path().join("theirs"));
        let mut runs = Vec::new();
        for root in [&ours, &theirs] {
            fs::create_dir(root).expect("root");
            runs.push(two_directories(root));
        }
        let [first, second] = runs[0].clone();
        let walked = walked(&ours, MAX_OPEN, replace_after(first, second.clone()));
        let [first, second] = runs[1].clone();
        let reference = walkdir_reference(&theirs, replace_after(first, second.clone()));
        assert_eq!(walked, reference);
        let name = second.file_name().expect("name").to_string_lossy();
        assert_eq!(
            walked.last(),
            Some(&Err(format!(
                "inspect ownership of ROOT/{name}: Not a directory (os error 20)"
            )))
        );
    }

    /// `dir` moved out of the tree to `moved`, a link to `outside` put in
    /// its place: the swap a walk must not follow.
    fn swap_for_link(dir: &Path, moved: &Path, outside: &Path) {
        fs::rename(dir, moved).expect("move");
        symlink(outside, dir).expect("link");
    }

    #[test]
    fn a_directory_swapped_for_a_link_once_given_is_not_listed_through_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        let sub = root.join("sub");
        fs::create_dir_all(sub.join("deeper")).expect("sub/deeper");
        fs::write(sub.join("deeper/mine"), "x").expect("mine");
        let outside = dir.path().join("outside");
        fs::create_dir_all(outside.join("deeper")).expect("outside/deeper");
        fs::write(outside.join("deeper/theirs"), "x").expect("theirs");
        let moved = dir.path().join("moved");
        let walked = walked(&root, MAX_OPEN, |given| {
            if given == sub {
                swap_for_link(&sub, &moved, &outside);
            }
        });
        assert!(
            !walked
                .iter()
                .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
            "{walked:#?}"
        );
        assert!(
            matches!(walked.last(), Some(Err(text)) if text.starts_with("inspect ownership of ROOT/sub: ")),
            "{walked:#?}"
        );
    }

    #[test]
    fn a_closed_listing_is_not_opened_again_through_a_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        let a = root.join("a");
        let outside = dir.path().join("outside");
        for name in ["d0", "d1"] {
            fs::create_dir_all(a.join(name)).expect("a/d");
            fs::write(a.join(name).join("mine"), "x").expect("mine");
            fs::create_dir_all(outside.join(name)).expect("outside/d");
            fs::write(outside.join(name).join("theirs"), "x").expect("theirs");
        }
        let moved = dir.path().join("moved");
        let mut swapped = false;
        // One listing open: `a`'s is closed while its first directory is
        // walked, its other one still to give, and opened again after.
        let walked = walked(&root, 1, |given| {
            if !swapped && given.ends_with("mine") {
                swap_for_link(&a, &moved, &outside);
                swapped = true;
            }
        });
        assert!(swapped);
        assert!(
            !walked
                .iter()
                .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
            "{walked:#?}"
        );
        let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
        assert_eq!(
            errors,
            [&Err(
                "inspect ownership of ROOT/a: Not a directory (os error 20)".to_owned()
            )],
            "{walked:#?}"
        );
    }

    #[test]
    fn a_directory_removed_while_it_is_listed_ends_its_listing_and_the_walk_goes_on() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let a = root.join("a");
        fs::create_dir(&a).expect("a");
        for name in ["1", "2"] {
            fs::write(a.join(name), "x").expect("file");
        }
        fs::create_dir(root.join("b")).expect("b");
        fs::write(root.join("b/file"), "x").expect("b/file");
        let mut seen = Vec::new();
        ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            if entry.path.parent() == Some(a.as_path()) && a.exists() {
                fs::remove_dir_all(&a).expect("remove");
            }
            seen.push(entry.path.clone());
            Ok(())
        })
        .expect("tree");
        assert!(seen.contains(&root.join("b/file")), "{seen:?}");
    }

    /// A tree whose `sub` holds the files `one` and `two`, and a directory
    /// `outside` beside it holding files of the same names: `(root, sub,
    /// outside)`.
    fn tree_and_outside(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let root = dir.join("root");
        let sub = root.join("sub");
        let outside = dir.join("outside");
        for at in [&sub, &outside] {
            fs::create_dir_all(at).expect("dir");
            for name in ["one", "two"] {
                fs::write(at.join(name), "x").expect("file");
            }
        }
        (root, sub, outside)
    }

    #[test]
    fn a_directory_swapped_for_a_link_mid_listing_keeps_the_links_target_owned() {
        if !sb_cli_core::testing::root_tests() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, sub, outside) = tree_and_outside(dir.path());
        let moved = dir.path().join("moved");
        let before = ["one", "two"].map(|name| ids_of(&outside.join(name)));
        let mut swapped = false;
        ensure_tree(&root, OTHER, &mut |entry: &Entry<'_>, ids| {
            chown(entry, ids)?;
            let path = entry.path.as_path();
            if !swapped && path.parent() == Some(sub.as_path()) {
                swap_for_link(&sub, &moved, &outside);
                swapped = true;
            }
            Ok(())
        })
        .expect("tree");
        assert!(swapped);
        assert_eq!(
            ["one", "two"].map(|name| ids_of(&outside.join(name))),
            before
        );
        assert_eq!(
            ["one", "two"].map(|name| ids_of(&moved.join(name))),
            [OTHER; 2]
        );
    }

    #[test]
    fn a_link_to_a_directory_outside_the_tree_keeps_its_target_owned() {
        if !sb_cli_core::testing::root_tests() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, _, outside) = tree_and_outside(dir.path());
        let link = root.join("link");
        symlink(&outside, &link).expect("link");
        let before = [&outside, &outside.join("one"), &outside.join("two")].map(|at| ids_of(at));
        ensure_tree(&root, OTHER, &mut chown).expect("tree");
        assert_eq!(
            [&outside, &outside.join("one"), &outside.join("two")].map(|at| ids_of(at)),
            before
        );
        assert_eq!(ids_of(&link), OTHER);
        assert_eq!(ids_of(&root.join("sub/one")), OTHER);
    }

    /// What the tree skips: a vanished entry anywhere; a link or a
    /// non-directory below the root only; no other error.
    #[test]
    fn gone_is_a_vanished_entry_or_a_swap_below_the_root() {
        let root = Path::new("/r");
        let below = Path::new("/r/d");
        let errno = |errno: rustix::io::Errno| io::Error::from_raw_os_error(errno.raw_os_error());
        assert!(gone(root, root, &errno(rustix::io::Errno::NOENT)));
        assert!(gone(below, root, &errno(rustix::io::Errno::NOENT)));
        for swapped in [rustix::io::Errno::LOOP, rustix::io::Errno::NOTDIR] {
            assert!(gone(below, root, &errno(swapped)));
            assert!(!gone(root, root, &errno(swapped)));
        }
        for other in [rustix::io::Errno::ACCESS, rustix::io::Errno::IO] {
            assert!(!gone(below, root, &errno(other)));
        }
        assert!(!gone(below, root, &io::Error::other("no errno")));
    }

    #[test]
    fn a_directory_swapped_for_a_file_before_its_listing_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let [first, second] = two_directories(root);
        fs::write(first.join("inner"), "x").expect("inner");
        let mut replace = replace_after(first.clone(), second.clone());
        let mut seen = Vec::new();
        let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
            let path = entry.path.as_path();
            replace(path);
            seen.push(path.to_path_buf());
            Ok(())
        })
        .expect("skipped");
        assert_eq!(seen.len(), changed);
        assert!(seen.contains(&second), "{seen:?}");
        assert!(seen.contains(&first.join("inner")), "{seen:?}");
    }

    #[test]
    fn a_directory_swapped_for_a_link_before_its_listing_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, sub, outside) = tree_and_outside(dir.path());
        fs::write(root.join("after"), "x").expect("after");
        let moved = dir.path().join("moved");
        let mut seen = Vec::new();
        ensure_tree(&root, OTHER, &mut |entry: &Entry<'_>, _| {
            if entry.path == sub {
                swap_for_link(&sub, &moved, &outside);
            }
            seen.push(entry.path.clone());
            Ok(())
        })
        .expect("skipped");
        assert!(seen.contains(&root.join("after")), "{seen:?}");
        assert!(
            !seen
                .iter()
                .any(|path| path.starts_with(&sub) && *path != sub),
            "{seen:?}"
        );
    }

    #[test]
    fn a_closed_listing_is_not_opened_again_through_a_link_above_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        let a = root.join("a");
        let outside = dir.path().join("outside");
        for name in ["d0", "d1"] {
            fs::create_dir_all(a.join("b").join(name)).expect("a/b/d");
            fs::write(a.join("b").join(name).join("mine"), "x").expect("mine");
            fs::create_dir_all(outside.join("b").join(name)).expect("outside/b/d");
            fs::write(outside.join("b").join(name).join("theirs"), "x").expect("theirs");
        }
        let moved = dir.path().join("moved");
        let mut swapped = false;
        // One listing open: `a/b`'s is closed while its first directory
        // is walked, and opened again by its path from the root after `a`,
        // a name above it, became a link to a tree of the same shape.
        let walked = walked(&root, 1, |given| {
            if !swapped && given.ends_with("mine") {
                swap_for_link(&a, &moved, &outside);
                swapped = true;
            }
        });
        assert!(swapped);
        assert!(
            !walked
                .iter()
                .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
            "{walked:#?}"
        );
        let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
        assert_eq!(
            errors,
            [&Err(
                "inspect ownership of ROOT/a/b: Too many levels of symbolic links (os error 40)"
                    .to_owned()
            )],
            "{walked:#?}"
        );
    }

    #[test]
    fn a_closed_listing_that_vanished_is_one_error_with_its_own_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        let a = root.join("a");
        for name in ["d0", "d1", "d2", "d3"] {
            fs::create_dir_all(a.join(name)).expect("a/d");
            fs::write(a.join(name).join("mine"), "x").expect("mine");
        }
        let mut removed = false;
        let walked = walked(&root, 1, |given| {
            if !removed && given.ends_with("mine") {
                fs::remove_dir_all(&a).expect("remove");
                removed = true;
            }
        });
        assert!(removed);
        let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
        assert_eq!(
            errors,
            [&Err(
                "inspect ownership of ROOT/a: No such file or directory (os error 2)".to_owned()
            )],
            "{walked:#?}"
        );
    }

    /// A root symlink passed with a trailing slash is still treated as a
    /// symlink, never dereferenced into its target directory.
    #[test]
    fn a_root_symlink_with_trailing_slash_is_not_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        fs::create_dir(&target).expect("target");
        fs::write(target.join("inside"), "x").expect("inside");
        let link = dir.path().join("link");
        symlink(&target, &link).expect("link");
        let with_slash = PathBuf::from(format!("{}/", link.display()));
        let mut walk = Walk::new(&with_slash, MAX_OPEN);
        let first = walk.next().expect("root").expect("ok");
        assert_eq!(
            FileType::from_raw_mode(first.stat.st_mode),
            FileType::Symlink
        );
        assert!(walk.next().is_none(), "must not descend into target");
    }
}
