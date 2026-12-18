use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::*;
use crate::exit::quiet_exit;

/// Long enough for a loaded host to wake a blocking thread; a watch
/// that works resolves in microseconds.
const WAIT: Duration = Duration::from_secs(10);
/// How long a watch with its reader still open is watched not
/// resolving: a regression that resolves at once shows well inside it.
const STILL: Duration = Duration::from_millis(200);

/// A runtime with the blocking pool and the timer, as sb's own.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a runtime")
}

/// The watch's error after the reader went: a broken pipe on sb's
/// output, the quiet 141.
fn assert_quiet_141(err: &OutputError) {
    assert_eq!(err.0.kind(), io::ErrorKind::BrokenPipe, "{err:?}");
    assert_eq!(quiet_exit(err), Some(141));
}

/// The reader end of a pipe dropped, with nothing written: the watch
/// on the write end resolves with the quiet 141, and stays resolved.
#[test]
fn a_pipe_whose_reader_went_resolves_with_no_write() {
    runtime().block_on(async {
        let (reader, writer) = io::pipe().expect("a pipe");
        let mut gone = ReaderGone::on(writer.as_fd()).expect("the watch");
        drop(reader);
        let err = tokio::time::timeout(WAIT, gone.wait())
            .await
            .expect("the watch resolved after the reader went");
        assert_quiet_141(&err);
        let again = tokio::time::timeout(WAIT, gone.wait())
            .await
            .expect("a later wait resolved at once");
        assert_quiet_141(&again);
    });
}

/// With the reader open, the watch stays pending, written to or not,
/// and the same watch resolves once the reader goes.
#[test]
fn a_pipe_with_its_reader_open_stays_pending() {
    runtime().block_on(async {
        let (reader, mut writer) = io::pipe().expect("a pipe");
        let mut gone = ReaderGone::on(writer.as_fd()).expect("the watch");
        assert!(
            tokio::time::timeout(STILL, gone.wait()).await.is_err(),
            "the watch resolved with its reader open"
        );
        writer.write_all(b"a line\n").expect("a write");
        assert!(
            tokio::time::timeout(STILL, gone.wait()).await.is_err(),
            "the watch resolved after a write, with its reader open"
        );
        drop(reader);
        let err = tokio::time::timeout(WAIT, gone.wait())
            .await
            .expect("the same watch resolved once the reader went");
        assert_quiet_141(&err);
    });
}

/// A socket whose peer closed resolves the watch, as a pipe does.
#[test]
fn a_socket_whose_peer_closed_resolves() {
    runtime().block_on(async {
        let (ours, peer) = UnixStream::pair().expect("a socket pair");
        let mut gone = ReaderGone::on(ours.as_fd()).expect("the watch");
        assert!(
            tokio::time::timeout(STILL, gone.wait()).await.is_err(),
            "the watch resolved with its peer open"
        );
        // A half-close is no hangup: the peer may still read.
        peer.shutdown(std::net::Shutdown::Write)
            .expect("a half-close");
        assert!(
            tokio::time::timeout(STILL, gone.wait()).await.is_err(),
            "the watch resolved at the peer's half-close"
        );
        drop(peer);
        let err = tokio::time::timeout(WAIT, gone.wait())
            .await
            .expect("the watch resolved after the peer closed");
        assert_quiet_141(&err);
    });
}

/// A regular file gets no watch: no poll is started, and a wait
/// never resolves.
#[test]
fn a_regular_file_holds_no_thread_and_never_resolves() {
    runtime().block_on(async {
        let file = tempfile::tempfile().expect("a file");
        let mut gone = ReaderGone::on(file.as_fd()).expect("no watch");
        assert!(gone.poll.is_none(), "a poll started on a regular file");
        assert!(gone.stop.is_none(), "an eventfd made for a regular file");
        assert!(
            tokio::time::timeout(STILL, gone.wait()).await.is_err(),
            "a wait on a regular file resolved"
        );
    });
}

/// The stop `eventfd` is close-on-exec, so no child holds it, and
/// non-blocking, so a stop never blocks.
#[test]
fn the_stop_is_close_on_exec_and_non_blocking() {
    runtime().block_on(async {
        let (_reader, writer) = io::pipe().expect("a pipe");
        let gone = ReaderGone::on(writer.as_fd()).expect("the watch");
        let stop = gone.stop.as_ref().expect("a stop on a pipe");
        let fd = rustix::io::fcntl_getfd(stop.as_fd()).expect("fd flags");
        assert!(fd.contains(rustix::io::FdFlags::CLOEXEC), "{fd:?}");
        let fl = rustix::fs::fcntl_getfl(stop.as_fd()).expect("status flags");
        assert!(fl.contains(rustix::fs::OFlags::NONBLOCK), "{fl:?}");
    });
}

/// Dropping the watch ends its poll at once, with the reader still
/// open, so its blocking thread is free.
#[test]
fn a_drop_frees_the_blocking_thread() {
    runtime().block_on(async {
        let (reader, writer) = io::pipe().expect("a pipe");
        let mut gone = ReaderGone::on(writer.as_fd()).expect("the watch");
        let poll = gone.poll.take().expect("a poll on a pipe");
        drop(gone);
        let woke = tokio::time::timeout(WAIT, poll)
            .await
            .expect("the poll ended after the drop")
            .expect("the poll didn't panic")
            .expect("the poll didn't fail");
        assert_eq!(woke, Woke::Stop);
        drop(reader);
    });
}
