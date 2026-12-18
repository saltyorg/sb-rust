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
mod tests;
