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
mod tests {
    use jiff::tz::TimeZone;
    use ratatui::style::Modifier;
    use sb_cli_core::theme::{Palette, Profile, Theme};

    use super::*;
    use crate::testing::{self, Rescue};

    fn format(profile: Profile) -> Format {
        Format::new(TimeZone::UTC, Theme::resolve(&Palette::default(), profile))
    }

    fn timed(n: u64, message: &[u8]) -> Line {
        Line {
            time: Some("2026-11-13T09:04:05Z".parse().expect("a time")),
            origin: b"app[7]".to_vec(),
            message: message.to_vec(),
            cut: 0,
            position: testing::position(n),
        }
    }

    #[test]
    fn a_stream_line_is_plain_under_the_plain_theme() {
        let mut out = Vec::new();
        let f = Format::new(TimeZone::UTC, Theme::plain());
        write_line(
            &mut out,
            &timed(1, b"\x1b[31mred\x1b[0m\nnext"),
            &f,
            &mut Vec::new(),
        )
        .expect("written");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "2026-11-13T09:04:05+0000 app[7]: red\nnext\n"
        );
    }

    #[test]
    fn a_stream_line_keeps_its_colours_under_colour() {
        let mut out = Vec::new();
        let f = format(Profile::Ansi);
        write_line(
            &mut out,
            &timed(1, b"\x1b[1;31mred\x1b[0m plain"),
            &f,
            &mut Vec::new(),
        )
        .expect("written");
        let out = String::from_utf8(out).expect("utf-8");
        assert_eq!(
            out,
            "2026-11-13T09:04:05+0000 app[7]: \x1b[1m\x1b[31mred\x1b[0m plain\n"
        );
    }

    #[test]
    fn reset_colours_are_no_colour() {
        let style = Style::new()
            .fg(Color::Reset)
            .bg(Color::Reset)
            .underline_color(Color::Reset)
            .add_modifier(Modifier::ITALIC);
        assert_eq!(
            ansi(style),
            anstyle::Style::new().effects(anstyle::Effects::ITALIC)
        );
        let style = Style::new()
            .fg(Color::Red)
            .bg(Color::Blue)
            .underline_color(Color::Green);
        assert_eq!(
            ansi(style),
            anstyle::Style::new()
                .fg_color(Some(anstyle::AnsiColor::Red.into()))
                .bg_color(Some(anstyle::AnsiColor::Blue.into()))
                .underline_color(Some(anstyle::AnsiColor::Green.into()))
        );
    }
    /// Lines of `n` bytes each, the line end included, numbered so a
    /// reader can tell them apart.
    fn numbered(lines: usize, n: usize) -> Vec<u8> {
        (0..lines)
            .flat_map(|i| {
                let mut line = format!("{i:06} ").into_bytes();
                line.resize(n - 1, b'x');
                line.push(b'\n');
                line
            })
            .collect()
    }

    /// A write takes at most `PIPE_BUF` bytes, cut after the last line
    /// end in them; a shorter one goes whole.
    #[test]
    fn a_paced_write_takes_whole_lines_up_to_pipe_buf() {
        let (mut reader, writer) = io::pipe().expect("a pipe");
        // Read as it comes, so the writes never wait on a small pipe.
        let reading = std::thread::spawn(move || {
            let mut got = Vec::new();
            io::Read::read_to_end(&mut reader, &mut got).expect("read");
            got
        });
        let mut paced = Paced::new(writer, CancellationToken::new());
        let text = numbered(10, 1000);
        assert_eq!(paced.write(&text).expect("written"), 4000);
        assert_eq!(paced.write(&text[..3000]).expect("written"), 3000);
        let mut long = vec![b'y'; 5000];
        long.push(b'\n');
        assert_eq!(paced.write(&long).expect("written"), PIPE_BUF);
        assert_eq!(paced.write(b"ab\ncd").expect("written"), 5);
        drop(paced);
        let got = reading.join().expect("the reader");
        assert_eq!(got.len(), 4000 + 3000 + PIPE_BUF + 5);
        assert_eq!(&got[..7000], [&text[..4000], &text[..3000]].concat());
    }

    /// A reader that stopped reading: the write waits on the full pipe,
    /// and the run's cancel ends it at once with [`cancelled`]'s error,
    /// the pipe holding whole lines. If the write never ends, the test
    /// reads the pipe after a while, so it fails rather than hangs.
    #[test]
    fn a_cancel_ends_a_write_stalled_on_a_full_pipe() {
        let (reader, writer) = io::pipe().expect("a pipe");
        let token = CancellationToken::new();
        let rescue = Rescue::after_cancel(reader, token.clone());
        let mut paced = Paced::new(writer, token);
        let started = std::time::Instant::now();
        let written = paced.write_all(&numbered(2000, 100));
        let took = started.elapsed();
        drop(paced);
        let got = rescue.read();
        let err = written.expect_err("the cancel ended the write");
        assert!(cancelled(&err), "{err}");
        assert_eq!(
            err.to_string(),
            "the run was cancelled while the stream's reader wasn't reading"
        );
        assert!(took < Duration::from_secs(2), "the write took {took:?}");
        assert_ne!(got.len(), 0, "nothing reached the pipe");
        assert_eq!(got, numbered(got.len() / 100, 100), "whole lines, in order");
    }

    /// A descriptor found full after the wait (`EAGAIN`) is waited on
    /// again, not an output error; the wait's cancel still ends it, and
    /// any other error is the write's.
    #[test]
    fn a_full_descriptor_is_waited_on_again() {
        let mut waits = 0;
        let mut writes = 0;
        let written = written_when_ready(
            || {
                waits += 1;
                Ok(())
            },
            || {
                writes += 1;
                if writes < 3 {
                    Err(rustix::io::Errno::AGAIN)
                } else {
                    Ok(7)
                }
            },
            || false,
        );
        assert_eq!(written.expect("written"), 7);
        assert_eq!((waits, writes), (3, 3));
        let mut waits = 0;
        let written = written_when_ready(
            || {
                waits += 1;
                if waits < 2 {
                    Ok(())
                } else {
                    Err(io::Error::other(Cancelled))
                }
            },
            || Err(rustix::io::Errno::AGAIN),
            || false,
        );
        assert!(cancelled(&written.expect_err("cancelled")));
        let written = written_when_ready(|| Ok(()), || Err(rustix::io::Errno::AGAIN), || true);
        assert!(cancelled(&written.expect_err("cancelled on EAGAIN")));
        let written = written_when_ready(|| Ok(()), || Err(rustix::io::Errno::PIPE), || false);
        let err = written.expect_err("no reader");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "{err}");
    }

    /// Dropping the stream's writer at the end of a run cancelled while
    /// nothing reads: its buffered lines' flush on drop meets the full
    /// pipe and the cancel, and the drop returns at once, so sb's exit
    /// doesn't wait for the reader.
    #[test]
    fn a_dropped_writer_on_a_full_pipe_returns_after_a_cancel() {
        let (reader, writer) = io::pipe().expect("a pipe");
        let token = CancellationToken::new();
        token.cancel();
        let rescue = Rescue::after_cancel(reader, token.clone());
        let mut paced = Paced::new(writer, token);
        let filled = paced.write_all(&numbered(2000, 100));
        assert!(cancelled(&filled.expect_err("the pipe filled")));
        let mut out = io::BufWriter::new(paced);
        out.write_all(b"a buffered line\n").expect("buffered");
        let started = std::time::Instant::now();
        drop(out);
        let took = started.elapsed();
        assert_ne!(rescue.read().len(), 0, "nothing reached the pipe");
        assert!(took < Duration::from_secs(1), "the drop took {took:?}");
    }

    /// A write that can go on goes on, the run cancelled or not; a reader
    /// gone is the write's broken pipe, not a cancel.
    #[test]
    fn only_a_stalled_write_sees_the_cancel() {
        let (mut reader, writer) = io::pipe().expect("a pipe");
        let token = CancellationToken::new();
        token.cancel();
        let mut paced = Paced::new(writer, token);
        paced.write_all(b"a\n").expect("written");
        let mut got = [0; 2];
        io::Read::read_exact(&mut reader, &mut got).expect("read");
        assert_eq!(&got, b"a\n");
        drop(reader);
        let err = paced.write_all(b"b\n").expect_err("no reader");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "{err}");
        assert!(!cancelled(&err));
    }
}
