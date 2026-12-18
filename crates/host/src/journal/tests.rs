use std::os::fd::OwnedFd;
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use rustix::event::{EventfdFlags, eventfd};
use tokio::time::timeout;

use super::*;

/// A user found gives its uid.
#[test]
fn a_user_found_gives_its_uid() {
    let uid = uid_with(COREDUMP_USER, |name| {
        assert_eq!(name, "systemd-coredump");
        Ok(Some(998))
    })
    .expect("looked up");
    assert_eq!(uid, Some(Uid::new(998)));
}

/// No such user (systemd-coredump not installed) isn't an error:
/// `Query::unit` then requires `_UID=0` (journal spec, decision 1).
#[test]
fn no_such_user_gives_none() {
    assert_eq!(
        uid_with(COREDUMP_USER, |_| Ok(None)).expect("looked up"),
        None
    );
}

/// host spec, Ownership: `look up user <u>: <cause>`.
#[test]
fn a_failed_lookup_names_the_user_and_the_cause() {
    let err = uid_with(COREDUMP_USER, |_| Err(nix::errno::Errno::EIO)).expect_err("fails");
    assert_eq!(err.user(), "systemd-coredump");
    assert_eq!(
        err.to_string(),
        "look up user systemd-coredump: Input/output error (os error 5)"
    );
}

/// The system's lookup: root is uid 0 on every host, and a name no
/// passwd entry can carry (`:` separates its fields) is no user.
#[test]
fn the_system_lookup_finds_root_and_not_a_name_with_a_colon() {
    assert_eq!(uid_of("root").expect("looked up"), Some(Uid::new(0)));
    assert_eq!(uid_of("no:such:user").expect("looked up"), None);
}

/// `coredump_uid` asks the system for systemd-coredump, whether or not
/// this host has the user. It restates the code on purpose: the real
/// lookup's line, which the invented cases stand in for, runs here, and
/// a lookup of a name whose answer differs on this host fails it.
#[test]
fn the_coredump_uid_is_the_systems_systemd_coredump() {
    assert_eq!(
        coredump_uid().expect("looked up"),
        uid_of("systemd-coredump").expect("looked up")
    );
}

/// A panic on the blocking pool is the caller's, with its payload.
#[tokio::test]
#[should_panic(expected = "the read's own panic")]
async fn a_panic_in_the_blocking_read_is_resumed_in_the_caller() {
    blocking(|| panic!("the read's own panic")).await;
}

/// The value comes back from the blocking pool.
#[tokio::test]
async fn the_blocking_value_comes_back() {
    assert_eq!(blocking(|| 7).await, 7);
}

// The wake wait (`FollowWait`), on an eventfd standing in for the
// follow's inotify descriptor: both are readable while something is
// queued on them, and a drain (here, nothing) is what empties them.

/// How long a wait may take to end once it should: far above a poll's
/// return, far below a viewer's patience.
const PROMPTLY: Duration = Duration::from_secs(1);

/// How long a wait that shouldn't end is given to show it doesn't.
const A_WHILE: Duration = Duration::from_millis(100);

/// `test` on a current-thread runtime of `blocking_threads` blocking
/// threads, shut down without waiting for them: a poll that a broken
/// stop leaves running fails the test (its `timeout`) instead of
/// hanging the runtime's drop.
fn on_runtime<T>(blocking_threads: usize, test: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(blocking_threads)
        .enable_time()
        .build()
        .expect("a runtime");
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| runtime.block_on(test)));
    runtime.shutdown_background();
    outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// A wake descriptor with nothing queued, and a duplicate of it to
/// write to.
fn quiet() -> (OwnedFd, OwnedFd) {
    let fd = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("an eventfd");
    let writer = rustix::io::fcntl_dupfd_cloexec(&fd, 0).expect("a duplicate");
    (fd, writer)
}

/// Something queued on the wake descriptor, as a journal write queues an
/// inotify event.
fn write_to(writer: &OwnedFd) {
    rustix::io::write(writer, &1u64.to_ne_bytes()).expect("written");
}

#[test]
fn a_write_wakes_a_pending_wait() {
    on_runtime(2, async {
        let (wake, writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        let task = tokio::spawn(async move { waiter.wait().await });
        tokio::time::sleep(A_WHILE).await;
        assert!(!task.is_finished(), "nothing written yet");
        write_to(&writer);
        let ended = timeout(PROMPTLY, task).await.expect("woken promptly");
        assert_eq!(ended.expect("the task ran").expect("polled"), Wake::Woken);
    });
}

/// Level-triggered, as `poll` is: a descriptor already readable wakes
/// the wait at once, and again until it is drained (here, the
/// eventfd's counter read).
#[test]
fn a_readable_descriptor_wakes_every_wait_until_drained() {
    on_runtime(2, async {
        let (wake, writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        write_to(&writer);
        for _ in 0..2 {
            let woken = timeout(PROMPTLY, waiter.wait()).await.expect("at once");
            assert_eq!(woken.expect("polled"), Wake::Woken);
        }
        let mut counter = [0; 8];
        rustix::io::read(&writer, &mut counter).expect("drained");
        assert!(
            timeout(A_WHILE, waiter.wait()).await.is_err(),
            "woken after the drain"
        );
    });
}

#[test]
fn a_wait_with_nothing_queued_stays_pending() {
    on_runtime(2, async {
        let (wake, _writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        assert!(
            timeout(A_WHILE, waiter.wait()).await.is_err(),
            "nothing woke it"
        );
    });
}

/// The viewer closing: its stop handle, used from another thread,
/// ends the pending wait.
#[test]
fn the_stop_handle_ends_a_pending_wait_promptly() {
    on_runtime(2, async {
        let (wake, _writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        let stop = waiter.stop_handle();
        let task = tokio::spawn(async move { waiter.wait().await });
        tokio::time::sleep(A_WHILE).await;
        assert!(!task.is_finished(), "pending before the stop");
        std::thread::spawn(move || stop.stop())
            .join()
            .expect("stopped");
        let ended = timeout(PROMPTLY, task).await.expect("stopped promptly");
        assert_eq!(ended.expect("the task ran").expect("polled"), Wake::Stopped);
    });
}

/// A stop is for good: every wait after it, and a clone's second stop,
/// returns `Stopped` at once.
#[test]
fn every_wait_after_a_stop_is_stopped_at_once() {
    on_runtime(2, async {
        let (wake, _writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        let stop = waiter.stop_handle();
        stop.stop();
        stop.clone().stop();
        for _ in 0..2 {
            let ended = timeout(PROMPTLY, waiter.wait()).await.expect("at once");
            assert_eq!(ended.expect("polled"), Wake::Stopped);
        }
    });
}

/// A stop wins over a queued event: the viewer is closing.
#[test]
fn a_stop_wins_over_a_readable_descriptor() {
    on_runtime(2, async {
        let (wake, writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        write_to(&writer);
        waiter.stop_handle().stop();
        let ended = timeout(PROMPTLY, waiter.wait()).await.expect("at once");
        assert_eq!(ended.expect("polled"), Wake::Stopped);
    });
}

/// A cancelled wait's poll woken before a stop: the next wait takes
/// its outcome, and the stop still wins.
#[test]
fn a_stop_wins_over_a_cancelled_waits_wake() {
    on_runtime(2, async {
        let (wake, writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        assert!(timeout(A_WHILE, waiter.wait()).await.is_err(), "cancelled");
        write_to(&writer);
        let woken = timeout(PROMPTLY, async {
            while !waiter.pending.as_ref().is_some_and(JoinHandle::is_finished) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        woken.await.expect("its poll was woken");
        waiter.stop_handle().stop();
        let ended = timeout(PROMPTLY, waiter.wait()).await.expect("at once");
        assert_eq!(ended.expect("polled"), Wake::Stopped);
    });
}

/// The stop eventfd is close-on-exec, so no child inherits it, and
/// non-blocking, so a stop never blocks.
#[test]
fn the_stop_eventfd_is_close_on_exec_and_non_blocking() {
    let (wake, _writer) = quiet();
    let waiter = FollowWait::with_wake(wake).expect("a waiter");
    let fd_flags = rustix::io::fcntl_getfd(&*waiter.stop).expect("getfd");
    assert!(
        fd_flags.contains(rustix::io::FdFlags::CLOEXEC),
        "{fd_flags:?}"
    );
    let status = rustix::fs::fcntl_getfl(&*waiter.stop).expect("getfl");
    assert!(status.contains(rustix::fs::OFlags::NONBLOCK), "{status:?}");
}

/// A wait dropped before it ends (a `select!` that took a key) leaves
/// its poll running; the next wait takes its outcome rather than
/// starting another: after two cancelled waits on a runtime of two
/// blocking threads, one is still free for another task.
#[test]
fn the_next_wait_takes_over_a_cancelled_one() {
    on_runtime(2, async {
        let (wake, writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        assert!(timeout(A_WHILE, waiter.wait()).await.is_err(), "cancelled");
        assert!(timeout(A_WHILE, waiter.wait()).await.is_err(), "again");
        let free = timeout(PROMPTLY, tokio::task::spawn_blocking(|| 7)).await;
        assert_eq!(free.expect("one poll, one thread").expect("ran"), 7);
        write_to(&writer);
        let woken = timeout(PROMPTLY, waiter.wait()).await.expect("woken");
        assert_eq!(woken.expect("polled"), Wake::Woken);
        assert!(waiter.pending.is_none(), "taken");
    });
}

/// Dropping the waiter (the viewer gone) ends its pending poll: on a
/// runtime of one blocking thread, held by that poll, the next blocking
/// task runs at once instead of queueing behind it for ever.
#[test]
fn dropping_the_waiter_frees_its_blocking_thread() {
    on_runtime(1, async {
        let (wake, _writer) = quiet();
        let mut waiter = FollowWait::with_wake(wake).expect("a waiter");
        assert!(timeout(A_WHILE, waiter.wait()).await.is_err(), "pending");
        drop(waiter);
        let freed = timeout(PROMPTLY, tokio::task::spawn_blocking(|| 7)).await;
        assert_eq!(freed.expect("the thread was freed").expect("ran"), 7);
    });
}
