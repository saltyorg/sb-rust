//! The lock that keeps a program sb writes out of the children it starts
//! meanwhile. A child forked while one of sb's threads holds a file open
//! for writing inherits that handle until its own exec (`O_CLOEXEC`, which
//! std sets on every file it opens, closes it only then), and running the
//! file while any process holds it for writing fails with ETXTBSY: one
//! process's threads race themselves (rust-lang/rust#114554,
//! <https://github.com/rust-lang/rust/issues/114554>; Go's
//! golang/go#22315, <https://github.com/golang/go/issues/22315>). Writing
//! a temporary name and renaming it doesn't help: the inode keeps the
//! inherited writer.
//!
//! So sb-exec starts every child under [`forking`] (shared: children
//! start side by side), and code that writes a file sb then runs opens,
//! writes and closes it under [`writing`] (exclusive; a copy of a local
//! file through [`copy_to_program`]). No fork then
//! copies a descriptor table holding such a handle: one taken before the
//! handle was opened can't hold it, and none is taken until it is closed.
//! That holds for every child sb starts, since clippy sends every spawn in
//! library and binary code through sb-exec (CONSTRAINTS.md, E4), and
//! whichever thread starts it (the runtime's, the blocking pool's, the
//! probes' threads). (A dependency's own child is outside it: crossterm's
//! `tput`, which its terminal size falls back to when the terminal can't
//! say, in the TUI.) It is the lock golang/go#22315 settles on, "either
//! many forks or many closes, but never both", the roles turned around as
//! Go's `syscall.ForkLock` turns them
//! (<https://go.dev/src/syscall/forkpipe2.go>): many forks, one writer.
//! One static for the process, as sb links one sb-cli-core.
//!
//! Why the writes hold it from open to close, and a program downloaded
//! over seconds is copied under it (release's `download_program`),
//! rather than waiting out the spawns in flight once the file is closed:
//! a spawn can return before its child has let go of what it inherited
//! (golang/go#22315 rules vfork out so: the parent resumes before the
//! child closes its descriptors). A child forked before the open, or
//! after the close, never has the handle at all.
//!
//! Why not the others rust-lang/rust#114554 and golang/go#22315 discuss:
//! retrying the exec on ETXTBSY (Go's `cmd/go` test-script runner,
//! <https://go.googlesource.com/go/+/23c0121e4eb259cc1087d0f79a0803cbc71f500b>)
//! waits the window out instead of closing it, and a child slow to reach
//! its exec outlasts any bound; `O_TMPFILE` with `linkat`, or a rename,
//! keeps the same inode and its inherited writer; `fexecve` checks the
//! same inode's writers; `O_CLOFORK` isn't in Linux; a writing child
//! (sb's tests' `sh`) is a process per file. std has no lock of its own to
//! take (its spawn's environment lock is private), and no crate offers
//! one.
//!
//! A closure under [`writing`] must not start a child (it would wait for
//! itself), and keeps to the open, the writes and the close: a sync of
//! the file reopens it after.

use std::fs::File;
use std::io;
use std::sync::{PoisonError, RwLock};

/// Shared while a child starts, exclusive while a program is written.
/// Nothing is guarded but the order, so a panic under it leaves nothing
/// to recover: a poisoned lock is taken as it is.
static LOCK: RwLock<()> = RwLock::new(());

/// `spawn`, a fork and exec, while no program file is open for writing:
/// the child's copy of the descriptor table is taken inside it.
pub fn forking<T>(spawn: impl FnOnce() -> T) -> T {
    let _shared = LOCK.read().unwrap_or_else(PoisonError::into_inner);
    spawn()
}

/// `write`, which opens, writes and closes a file sb will run, while no
/// child starts.
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    let _exclusive = LOCK.write().unwrap_or_else(PoisonError::into_inner);
    write()
}

/// Why [`copy_to_program`] failed: the program's file couldn't be opened,
/// or the copy into it failed part way (the file then exists, part
/// written, unless what `open` returned beside it removes it when
/// dropped).
#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    /// `open`'s error.
    #[error(transparent)]
    Open(io::Error),
    /// The read of `from` or the write to the file.
    #[error(transparent)]
    Copy(io::Error),
}

impl From<CopyError> for io::Error {
    fn from(err: CopyError) -> Self {
        match err {
            CopyError::Open(err) | CopyError::Copy(err) => err,
        }
    }
}

/// `from` copied into a program's file that `open` makes, the file
/// opened, written and closed under [`writing`]: what `open` returned
/// beside it (a temporary file's path, say), and the bytes copied. `from`
/// is read under the lock too, so it is a local file already whole (a
/// download, a decompression's scratch file): a network read or a
/// decompression there would hold every child start back as long. On a
/// failed copy what `open` returned is dropped, under the lock.
///
/// # Errors
///
/// [`CopyError::Open`] when `open` fails, [`CopyError::Copy`] when the
/// copy does.
pub fn copy_to_program<T>(
    from: &mut impl io::Read,
    open: impl FnOnce() -> io::Result<(File, T)>,
) -> Result<(T, u64), CopyError> {
    writing(|| {
        let (mut file, kept) = open().map_err(CopyError::Open)?;
        let copied = io::copy(from, &mut file).map_err(CopyError::Copy)?;
        drop(file);
        Ok((kept, copied))
    })
}

/// The unit tests that take [`LOCK`]'s exclusive side or look at its
/// state run one at a time under this: std's `RwLock` lets no new reader
/// in while a writer waits, so one test's writer would hold back another's
/// child start, or fail its look at the lock.
#[cfg(test)]
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::{TryLockError, mpsc};

    use super::*;
    use crate::testing::fork_held;

    /// Whether `taken` is the lock refusing for now (a poisoned lock,
    /// which the panic test leaves, is taken all the same).
    fn refused<T>(taken: &Result<T, TryLockError<T>>) -> bool {
        matches!(taken, Err(TryLockError::WouldBlock))
    }

    #[test]
    fn a_program_is_not_written_while_a_child_starts() {
        let _one = one_at_a_time();
        let held = fork_held();
        assert!(refused(&LOCK.try_write()), "a writer got in");
        drop(held);
        assert_eq!(writing(|| 1), 1);
    }

    #[test]
    fn no_child_starts_while_a_program_is_written() {
        let _one = one_at_a_time();
        let (inside, entered) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let writer = std::thread::spawn(move || {
            writing(|| {
                inside.send(()).expect("inside");
                let _ = released.recv();
            });
        });
        entered.recv().expect("writing");
        assert!(refused(&LOCK.try_read()), "a child start got in");
        drop(release);
        writer.join().expect("writer");
        assert_eq!(forking(|| 2), 2);
    }

    #[test]
    fn children_start_side_by_side() {
        let _one = one_at_a_time();
        let _held = fork_held();
        assert!(
            !refused(&LOCK.try_read()),
            "one child's start held another's back"
        );
        assert_eq!(forking(|| 3), 3);
    }

    /// A reader that checks, on each read, that no child can start, and
    /// then fails or gives its bytes.
    struct Checked<'a>(&'a [u8], bool);

    impl io::Read for Checked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(refused(&LOCK.try_read()), "read outside the lock");
            if self.1 {
                return Err(io::Error::other("cut"));
            }
            self.0.read(buf)
        }
    }

    /// The open, the copy and the close all happen under the lock, and
    /// the lock is free again after.
    #[test]
    fn a_program_is_opened_copied_and_closed_under_the_lock() {
        let _one = one_at_a_time();
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("program");
        let (kept, copied) = copy_to_program(&mut Checked(b"the program", false), || {
            assert!(refused(&LOCK.try_read()), "opened outside the lock");
            Ok((File::create(&path)?, "kept"))
        })
        .expect("copied");
        assert_eq!((kept, copied), ("kept", 11));
        assert_eq!(std::fs::read(&path).expect("read"), b"the program");
        assert_eq!(forking(|| 6), 6);
    }

    /// A failed open and a failed copy are told apart, and on a failed
    /// copy what `open` returned is dropped.
    #[test]
    fn a_failed_open_and_a_failed_copy_are_told_apart() {
        let _one = one_at_a_time();
        let dir = tempfile::tempdir().expect("dir");
        let opened = copy_to_program(&mut Checked(b"", false), || {
            Ok((File::open(dir.path().join("missing"))?, ()))
        });
        std::assert_matches!(opened, Err(CopyError::Open(_)));
        let dropped = std::rc::Rc::new(());
        let kept = std::rc::Rc::clone(&dropped);
        let copied = copy_to_program(&mut Checked(b"", true), || {
            Ok((File::create(dir.path().join("program"))?, kept))
        });
        let Err(CopyError::Copy(err)) = copied else {
            panic!("not a failed copy");
        };
        assert_eq!(io::Error::from(CopyError::Copy(err)).to_string(), "cut");
        assert_eq!(std::rc::Rc::strong_count(&dropped), 1, "kept, not dropped");
    }

    #[test]
    fn a_panic_under_the_lock_leaves_it_usable() {
        let _one = one_at_a_time();
        let panicked = std::panic::catch_unwind(|| writing(|| panic!("write failed")));
        std::assert_matches!(panicked, Err(_));
        assert_eq!(forking(|| 4), 4);
        assert_eq!(writing(|| 5), 5);
    }
}
