//! Test support (`testing` feature; tui spec, Project Structure): a fake
//! source the test drives by hand, for the viewer's tests against the
//! source protocol.

use std::str::FromStr as _;
use std::time::Duration;

use sb_host::journal::Cursor;
use tokio::sync::mpsc;

use crate::source::{Event, Inner, Line, Outbox, Position, Request, SourceHandle};

/// A fake source: the test reads the viewer's requests and sends the
/// events it chooses.
#[derive(Debug)]
pub struct FakeSource {
    requests: mpsc::UnboundedReceiver<Request>,
    outbox: Outbox,
}

/// A source handle whose requests reach the returned [`FakeSource`],
/// which sends through `outbox`.
#[must_use]
pub fn fake_source(outbox: Outbox) -> (SourceHandle, FakeSource) {
    let (handle, requests) = SourceHandle::detached(outbox.generation());
    (handle, FakeSource { requests, outbox })
}

impl FakeSource {
    /// The next request the viewer sent, if one is waiting.
    pub fn request(&mut self) -> Option<Request> {
        self.requests.try_recv().ok()
    }

    /// Resolves once the viewer is gone (its channel's receiver
    /// dropped), so a test can keep the source open until then.
    pub async fn viewer_gone(&self) {
        self.outbox.closed().await;
    }

    /// Send `event` as the source would. `false` once the viewer is gone.
    #[must_use]
    pub fn send(&self, event: Event) -> bool {
        self.outbox.send(event)
    }

    /// Send `event` tagged with another generation, as a source the
    /// viewer left would have.
    #[must_use]
    pub fn send_stale(&self, event: Event) -> bool {
        let stale = self.outbox.generation().next();
        self.outbox.retagged(stale).send(event)
    }
}

/// A position that orders as `n` does: a journal cursor of one boot,
/// sequence number `n`.
///
/// # Panics
///
/// Never: the cursor text is well formed.
#[must_use]
pub fn position(n: u64) -> Position {
    let id = "1".repeat(32);
    let text = format!("s={id};i={n:x};b={id};m={n:x};t={n:x};x=0");
    let cursor = Cursor::from_str(&text).expect("a cursor's text");
    Position(Inner::Journal(cursor))
}

/// A line at `position(n)` with `message`, no time and no origin.
#[must_use]
pub fn line(n: u64, message: &str) -> Line {
    Line {
        time: None,
        origin: Vec::new(),
        message: message.as_bytes().to_vec(),
        cut: 0,
        position: position(n),
    }
}

/// The variable naming, in whole milliseconds, how long a test build of
/// sb's exit drain waits, in place of its 150 ms and its 1 s answer wait
/// (the term module's `DRAIN` and `ANSWER_WAIT`): the double-click tests
/// (sb's edit.rs and fact.rs) send mouse reports as the screen leaves,
/// and a stretched drain leaves their harness time to, on a loaded host
/// too.
pub const EXIT_DRAIN_VAR: &str = "SB_TEST_EXIT_DRAIN_MS";

/// [`EXIT_DRAIN_VAR`]'s wait, when it is set.
///
/// # Panics
///
/// When it is set to anything but whole milliseconds: a test's mistake.
pub fn exit_drain() -> Option<Duration> {
    let value = std::env::var_os(EXIT_DRAIN_VAR)?;
    match value.to_str().map(str::parse) {
        Some(Ok(ms)) => Some(Duration::from_millis(ms)),
        _ => panic!(
            "{EXIT_DRAIN_VAR}={}: not whole milliseconds",
            value.display()
        ),
    }
}
/// A pipe's reader held for a write that the run's cancel should end
/// while nothing reads: `token` is cancelled after 300 ms, and if the
/// write still hasn't ended 3 s later, the pipe is read to the end, so a
/// write that never sees the cancel fails its test rather than hangs it.
#[cfg(test)]
pub(crate) struct Rescue {
    done: std::sync::mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Option<std::io::PipeReader>>,
}

#[cfg(test)]
impl Rescue {
    /// Cancels `token` shortly, and holds `reader`.
    pub(crate) fn after_cancel(
        mut reader: std::io::PipeReader,
        token: tokio_util::sync::CancellationToken,
    ) -> Self {
        let (done, ended) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let waited = |wait| {
                !matches!(
                    ended.recv_timeout(wait),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                )
            };
            if waited(Duration::from_millis(300)) {
                return Some(reader);
            }
            token.cancel();
            if waited(Duration::from_secs(3)) {
                return Some(reader);
            }
            std::io::copy(&mut reader, &mut std::io::sink()).expect("drained");
            None
        });
        Self { done, thread }
    }

    /// What the pipe holds once the write ended and its writer is
    /// dropped.
    ///
    /// # Panics
    ///
    /// When the write didn't end until the pipe was read.
    pub(crate) fn read(self) -> Vec<u8> {
        drop(self.done);
        let mut reader = self
            .thread
            .join()
            .expect("the rescue")
            .expect("the write ended only once the pipe was read");
        let mut got = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut got).expect("read");
        got
    }
}
