//! The inline fallback's lines (tui spec, "The inline fallback"): log
//! lines as the screen shows them, plain or in colour, for the stream a
//! piped stdout gets.
//!
//! - Every line goes through [`line::text`], the viewer's one text path
//!   (`DisplayText`, the record cap, the profile's colours), so the stream
//!   holds what the screen shows.
//! - Colour on the stream is each span's style as anstyle renders it
//!   (<https://docs.rs/anstyle/1.0.14/anstyle/struct.Style.html#method.render>),
//!   through ratatui-core's conversions.
//! - The stream writes through [`Paced`], so a reader that stops reading
//!   doesn't keep the run's cancel (Ctrl-C, SIGTERM) from ending it.

use std::io::{self, Write};
use std::os::fd::AsFd;
use std::time::Duration;

use ratatui::style::{Color, Style};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pipe::PIPE_BUF;
use tokio_util::sync::CancellationToken;

use crate::line::{self, Format};
use crate::source::Line;

/// `line` on `out` as the stream writes it: its screen lines, each span in
/// its style (none under the plain theme), each screen line made in
/// `text` (the caller's, reused from line to line) and written in one
/// `write_all`.
///
/// One write a line keeps a cancel from cutting one: std's `BufWriter`
/// takes a write that fits its spare room whole, and writes its buffer
/// out before one that doesn't (`write_all`, checked against std
/// 1.100.1's source; <https://doc.rust-lang.org/1.100.1/std/io/struct.BufWriter.html>),
/// so the buffer it hands [`Paced`] ends on a line end. A line at least
/// as long as the buffer (8 KiB) skips it and goes to [`Paced`] whole,
/// which writes it in `PIPE_BUF` pieces; so a line longer than
/// `PIPE_BUF`, buffered (4 to 8 KiB) or not, can still be cut by a cancel.
/// Why not std's `LineWriter`: it writes each line on its own, a `poll`
/// and a `write` a line where `BufWriter` makes one for 8 KiB of them.
///
/// # Errors
///
/// The write's error.
pub(crate) fn write_line(
    out: &mut impl Write,
    line: &Line,
    format: &Format,
    text: &mut Vec<u8>,
) -> io::Result<()> {
    for screen_line in line::text(line, format).lines {
        text.clear();
        for span in screen_line.spans {
            let style = ansi(span.style);
            // Skip fmt machinery for unstyled spans
            // (<https://docs.rs/anstyle/1.0.15/anstyle/struct.Style.html#method.is_plain>).
            if style.is_plain() {
                text.extend_from_slice(span.content.as_bytes());
            } else {
                write!(
                    text,
                    "{}{}{}",
                    style.render(),
                    span.content,
                    style.render_reset()
                )?;
            }
        }
        text.push(b'\n');
        out.write_all(text)?;
    }
    Ok(())
}

/// `style` as anstyle's. `Reset` is no colour: ratatui-core's
/// `From<Color> for anstyle::Color` panics on it.
pub(crate) fn ansi(style: Style) -> anstyle::Style {
    let colour = |c: Option<Color>| c.filter(|c| *c != Color::Reset).map(anstyle::Color::from);
    anstyle::Style::new()
        .fg_color(colour(style.fg))
        .bg_color(colour(style.bg))
        .underline_color(colour(style.underline_color))
        .effects(style.add_modifier.into())
}

/// How long a write waits on a descriptor that takes no bytes before it
/// looks at the run's token again.
const STALL_CHECK: Duration = Duration::from_millis(100);

/// A stream's stdout or stderr: each write first waits until the
/// descriptor takes bytes, a `poll` for `POLLOUT` (rustix's,
/// <https://docs.rs/rustix/1.1.6/rustix/event/fn.poll.html>) that looks at
/// the run's token every [`STALL_CHECK`] while it waits, and fails with
/// [`cancelled`]'s error once the token is cancelled. A write that can go
/// on goes on, cancelled or not, so the reader gets what it got before
/// whenever it keeps reading. A reader gone sets `POLLERR`, so the write
/// is made and fails with `EPIPE` (cli-core's quiet 141, as before).
///
/// Each write is at most `PIPE_BUF` bytes (rustix's,
/// <https://docs.rs/rustix/1.1.6/rustix/pipe/constant.PIPE_BUF.html>: 4096
/// on Linux, the size up to which a pipe write is atomic, pipe(7)), cut
/// after its last line end
/// when there is one: Linux reports a pipe writable once one of its
/// page-sized buffers is free (`pipe_poll`, `pipe_write` in
/// <https://github.com/torvalds/linux/blob/master/fs/pipe.c>), so such a
/// write to a pipe or a FIFO doesn't block (a socket's write after
/// `POLLOUT` still can, until its reader reads or goes), and a write cut
/// short by a cancel leaves the reader whole lines (all but a line longer
/// than `PIPE_BUF`).
///
/// A write that finds the descriptor full after all (`EAGAIN`: another
/// holder of its file description set `O_NONBLOCK`) waits again.
///
/// The wait looks at the token on a timer rather than waking on it, as
/// cli-core's `ReaderGone` does with an eventfd: the token's cancel would
/// need its own eventfd and a task to signal it, for a wait that ends
/// within [`STALL_CHECK`] anyway, and only while the reader is stopped.
///
/// The wait blocks the runtime's thread, as the blocking write it
/// replaces did: that keeps the log's source from reading on while
/// nothing reads the stream, the backpressure the stream relies on (its
/// events come on an unbounded channel). Why not tokio's async stdout or
/// a write on the blocking pool raced against the token: the runtime
/// would run the source meanwhile, and the channel would grow for as long
/// as the reader is stopped. Why not `O_NONBLOCK`: it is set on the open
/// file description fd 1 shares with the shell and the rest of the
/// pipeline (cli-core's `ReaderGone` gives the same reason).
#[derive(Debug)]
pub(crate) struct Paced<F> {
    fd: F,
    token: CancellationToken,
}

impl<F: AsFd> Paced<F> {
    /// Writes on `fd`, given up once `token` is cancelled while `fd`
    /// takes nothing.
    pub(crate) fn new(fd: F, token: CancellationToken) -> Self {
        Self { fd, token }
    }

    /// Wait until `fd` takes bytes (or reports an error the write will
    /// meet), or the token is cancelled meanwhile. A failed `poll` leaves
    /// the write to block, as before.
    fn wait(&self) -> io::Result<()> {
        let stall = Timespec::try_from(STALL_CHECK).map_err(io::Error::other)?;
        let zero = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        loop {
            let cancelled = self.token.is_cancelled();
            let timeout = if cancelled { &zero } else { &stall };
            let mut fds = [PollFd::new(&self.fd, PollFlags::OUT)];
            match poll(&mut fds, Some(timeout)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                Ok(_) | Err(_) => return Ok(()),
            }
            if cancelled || self.token.is_cancelled() {
                return Err(io::Error::other(Cancelled));
            }
        }
    }
}

impl<F: AsFd> Write for Paced<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let piece = &buf[..buf.len().min(PIPE_BUF)];
        let piece = match piece.iter().rposition(|&b| b == b'\n') {
            Some(end) if piece.len() < buf.len() => &piece[..=end],
            _ => piece,
        };
        written_when_ready(
            || self.wait(),
            || rustix::io::write(&self.fd, piece),
            || self.token.is_cancelled(),
        )
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `write`'s count once `wait` lets it go, waiting again each time the
/// descriptor turns out full (`EAGAIN`) unless already cancelled.
fn written_when_ready(
    mut wait: impl FnMut() -> io::Result<()>,
    mut write: impl FnMut() -> rustix::io::Result<usize>,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<usize> {
    loop {
        wait()?;
        match write() {
            Err(rustix::io::Errno::AGAIN) if cancelled() => {
                return Err(io::Error::other(Cancelled));
            }
            Err(rustix::io::Errno::AGAIN) => {}
            written => return Ok(written?),
        }
    }
}

/// The error a [`Paced`] write ends with when the run is cancelled while
/// nothing reads.
#[derive(Debug)]
struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the run was cancelled while the stream's reader wasn't reading")
    }
}

impl std::error::Error for Cancelled {}

/// Whether `err` is a [`Paced`] write's: the run cancelled while nothing
/// read the stream.
pub(crate) fn cancelled(err: &io::Error) -> bool {
    matches!(err.get_ref(), Some(inner) if inner.is::<Cancelled>())
}

#[cfg(test)]
mod tests;
