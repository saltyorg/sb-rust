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
