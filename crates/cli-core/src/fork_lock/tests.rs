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
