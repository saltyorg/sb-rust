use std::sync::Mutex;

use sb_cli_core::theme::{Palette, Profile};

use super::*;
use crate::source::PageKind;
use crate::testing::{FakeSource, Rescue, fake_source, line};

/// How the stream ended, what it wrote on stdout and stderr, and the
/// requests its source got, after `drive` has driven the fake source
/// (the stream's token in hand); its reader never goes.
async fn streamed(
    drive: impl AsyncFnOnce(&mut FakeSource, &CancellationToken),
) -> (Result<Ending, String>, String, String, Vec<Request>) {
    let mut out = Vec::new();
    let (ending, err, requests) = streamed_into(&mut out, std::future::pending(), drive).await;
    let out = String::from_utf8(out).expect("utf-8");
    (ending.map_err(|e| e.to_string()), out, err, requests)
}

/// As [`streamed`], with stdout `out` and stdout's reader-gone
/// watch `gone`, the ending as the stream returned it.
async fn streamed_into(
    out: &mut impl io::Write,
    gone: impl Future<Output = exit::OutputError>,
    drive: impl AsyncFnOnce(&mut FakeSource, &CancellationToken),
) -> (anyhow::Result<Ending>, String, Vec<Request>) {
    let slot = Arc::new(Mutex::new(None));
    let held = Arc::clone(&slot);
    let open: Open = Box::new(move |outbox| {
        let (handle, fake) = fake_source(outbox);
        *held.lock().expect("the slot") = Some(fake);
        handle
    });
    let format = Format::new(jiff::tz::TimeZone::UTC, Theme::plain());
    let token = CancellationToken::new();
    let mut err = Vec::new();
    let mut requests = Vec::new();
    let (ending, ()) = tokio::join!(
        stream_log(open, &format, &token, gone, out, &mut err),
        async {
            // The stream opened its source at its first poll.
            tokio::task::yield_now().await;
            let mut fake = slot.lock().expect("the slot").take().expect("opened");
            drive(&mut fake, &token).await;
            requests.extend(std::iter::from_fn(|| fake.request()));
        }
    );
    (ending, String::from_utf8(err).expect("utf-8"), requests)
}

/// Stdout whose reader goes after `flushes` flushes: from then on,
/// every write and flush fails with a broken pipe, as a pipe's write
/// end does (pipe(7)). Hand-written: no crate in the tree has a sync
/// `io::Write` that fails on demand (tokio-test's mock is async, and
/// not a dependency).
struct Closing {
    bytes: Vec<u8>,
    flushes: usize,
}

impl Closing {
    fn broken(&self) -> io::Result<()> {
        if self.flushes == 0 {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

impl io::Write for Closing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.broken()?;
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.broken()?;
        self.flushes -= 1;
        Ok(())
    }
}

/// The stream's ending, within a bound, so a stream that never ends
/// fails with a message rather than hanging the run.
async fn ended_within(
    streamed: impl Future<Output = (anyhow::Result<Ending>, String, Vec<Request>)>,
) -> (anyhow::Result<Ending>, String, Vec<Request>) {
    tokio::time::timeout(std::time::Duration::from_secs(10), streamed)
        .await
        .expect("the stream ended within 10 s")
}

/// An ending that is sb's quiet exit for a gone reader: cli-core's
/// output error with a broken pipe in its chain, so 141.
fn assert_quiet_141(ending: &anyhow::Result<Ending>) {
    let err = ending.as_ref().expect_err("the stream ended with an error");
    let output = err
        .chain()
        .find_map(|e| e.downcast_ref::<exit::OutputError>())
        .expect("cli-core's output error in the chain");
    assert_eq!(exit::quiet_exit(err.as_ref()), Some(141), "{output}");
}

/// The stream on `out`, the tail then one followed line, its reader
/// never watched: the ending, within a bound.
async fn a_followed_line_on(out: &mut impl io::Write) -> anyhow::Result<Ending> {
    let (ending, _, _) = ended_within(streamed_into(
        out,
        std::future::pending(),
        async |fake, _| {
            assert!(fake.send(tail_page(vec![line(1, "a"), line(2, "b")])));
            turns().await;
            assert!(fake.send(Event::Followed(vec![line(3, "c")])));
            fake.viewer_gone().await;
        },
    ))
    .await;
    ending
}

/// The reader went after the tail: the next followed line fails, at
/// its write on stdout as it is, and at the batch's flush through the
/// `BufWriter` `inline` wraps stdout in; either way the stream ends
/// with the quiet 141.
#[tokio::test]
async fn a_reader_gone_at_a_followed_line_ends_with_141() {
    let closing = || Closing {
        bytes: Vec::new(),
        flushes: 1,
    };
    let mut out = closing();
    assert_quiet_141(&a_followed_line_on(&mut out).await);
    assert_eq!(String::from_utf8_lossy(&out.bytes), "a\nb\n");
    let mut buffered = io::BufWriter::new(closing());
    assert_quiet_141(&a_followed_line_on(&mut buffered).await);
    assert_eq!(String::from_utf8_lossy(&buffered.get_ref().bytes), "a\nb\n");
}

/// The watch saw the reader go, with no event after the tail: the
/// stream ends with the quiet 141 at once, writing nothing more.
#[tokio::test]
async fn a_reader_gone_with_no_new_line_ends_with_141() {
    let (went, gone) = tokio::sync::oneshot::channel::<()>();
    let gone = async {
        gone.await.ok();
        exit::output_error(io::ErrorKind::BrokenPipe.into())
    };
    let mut out = Vec::new();
    let (ending, _, requests) = ended_within(streamed_into(&mut out, gone, async |fake, _| {
        assert!(fake.send(tail_page(vec![line(1, "a")])));
        turns().await;
        went.send(()).expect("the stream waits on the watch");
        // The source stays open until the stream ends: only the watch
        // can end it.
        fake.viewer_gone().await;
    }))
    .await;
    assert_quiet_141(&ending);
    assert_eq!(String::from_utf8_lossy(&out), "a\n");
    assert_eq!(requests, [Request::Tail, Request::Follow(true)]);
}

/// A reader that stopped reading: the stream's write waits on the
/// full pipe, and the run's cancel then ends the stream as cancelled,
/// not with an output error.
#[tokio::test]
async fn a_cancel_while_the_reader_stopped_ends_the_stream_cancelled() {
    let (reader, writer) = io::pipe().expect("a pipe");
    let token = CancellationToken::new();
    let rescue = Rescue::after_cancel(reader, token.clone());
    let mut out = io::BufWriter::new(stream::Paced::new(writer, token.clone()));
    let mut err = Vec::new();
    let slot = Arc::new(Mutex::new(None));
    let held = Arc::clone(&slot);
    let open: Open = Box::new(move |outbox| {
        let (handle, fake) = fake_source(outbox);
        *held.lock().expect("the slot") = Some(fake);
        handle
    });
    let format = Format::new(jiff::tz::TimeZone::UTC, Theme::plain());
    let wide = "x".repeat(100);
    let (ending, ()) = tokio::join!(
        stream_log(
            open,
            &format,
            &token,
            std::future::pending(),
            &mut out,
            &mut err
        ),
        async {
            tokio::task::yield_now().await;
            let fake = slot.lock().expect("the slot").take().expect("opened");
            let lines = (0..2000).map(|i| line(i, &wide)).collect();
            assert!(fake.send(tail_page(lines)));
            fake.viewer_gone().await;
        }
    );
    drop(out.into_parts());
    rescue.read();
    assert_eq!(ending.expect("no error"), Ending::Cancelled);
}

/// The stream as `inline` writes it, a `BufWriter` on a recorded,
/// paced stdout, coloured: a cancel while the reader stopped leaves
/// the pipe ending on a whole line, whatever the lines' width. The
/// token is cancelled first: the writes go on until the pipe is full,
/// and the first that waits ends the stream.
#[test]
fn a_cancelled_stream_leaves_whole_lines() {
    let format = Format::new(
        jiff::tz::TimeZone::UTC,
        Theme::resolve(&Palette::default(), Profile::Ansi),
    );
    let mut cut = Vec::new();
    for width in (20..=60).chain([300, 301, 302, 303, 500, 1000]) {
        let (reader, writer) = io::pipe().expect("a pipe");
        let token = CancellationToken::new();
        token.cancel();
        let rescue = Rescue::after_cancel(reader, token.clone());
        let mut out = io::BufWriter::new(tail::Tracked::stdout(stream::Paced::new(writer, token)));
        let mut err = Vec::new();
        let body = "x".repeat(width);
        let lines = (0..2000)
            .map(|n| source::Line {
                time: Some("2026-11-13T09:04:05Z".parse().expect("a time")),
                origin: b"app[42]".to_vec(),
                message: format!("line {n} {body}").into_bytes(),
                cut: 0,
                position: crate::testing::position(n),
            })
            .collect();
        let page = source::Tagged {
            generation: Generation::default(),
            event: tail_page(lines),
        };
        let written = write_events(std::iter::once(page), &format, &mut out, &mut err);
        drop(out.into_parts());
        let got = rescue.read();
        let written = written.expect_err("the cancel ended the stream");
        assert!(stream::cancelled(&written), "width {width}: {written}");
        assert_ne!(got.len(), 0, "width {width}: nothing reached the pipe");
        if got.last() != Some(&b'\n') {
            let tail = String::from_utf8_lossy(&got[got.len().saturating_sub(40)..]);
            cut.push((width, tail.into_owned()));
        }
    }
    assert_eq!(cut, [], "widths whose last line was cut");
}

/// A notice on stderr is one write, as a stream line is, so a cancel
/// doesn't cut it.
#[test]
fn a_notice_is_one_write() {
    #[derive(Default)]
    struct Writes(Vec<Vec<u8>>);
    impl io::Write for Writes {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let format = Format::new(jiff::tz::TimeZone::UTC, Theme::plain());
    let mut err = Writes::default();
    let notices =
        [Notice::Stopped, Notice::ReadFailed("gone".into())].map(|notice| source::Tagged {
            generation: Generation::default(),
            event: Event::Notice(notice),
        });
    let written = write_events(notices.into_iter(), &format, &mut Vec::new(), &mut err);
    assert_eq!(written.expect("written"), None);
    let expected = [Notice::Stopped, Notice::ReadFailed("gone".into())]
        .map(|notice| format!("{notice}\n").into_bytes());
    assert_eq!(err.0, expected);
}

/// Turns enough for the stream to take what was sent: `join!` polls
/// its branches in turn, either first.
async fn turns() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

fn tail_page(lines: Vec<source::Line>) -> Event {
    Event::Page {
        kind: PageKind::Tail,
        oldest: lines.first().map(|l| l.position.clone()),
        newest: lines.last().map(|l| l.position.clone()),
        lines,
        more_older: true,
        more_newer: false,
    }
}

/// The tail, then followed lines on stdout; a notice on stderr; the
/// token ends it as cancelled.
#[tokio::test]
async fn the_stream_writes_the_tail_then_the_follow_until_the_token() {
    let (ending, out, err, requests) = streamed(async |fake, token| {
        assert!(fake.send(tail_page(vec![line(1, "a"), line(2, "b")])));
        turns().await;
        assert!(fake.send(Event::Notice(Notice::Stopped)));
        assert!(fake.send(Event::Followed(vec![line(3, "c\x1b]0;t\x07")])));
        turns().await;
        token.cancel();
    })
    .await;
    assert_eq!(ending, Ok(Ending::Cancelled));
    assert_eq!(out, "a\nb\nc\n");
    assert_eq!(err, "container stopped; waiting for it to start again\n");
    assert_eq!(requests, [Request::Tail, Request::Follow(true)]);
}

/// A follow that can't start ends the stream: it would wait for
/// nothing. What came before it is written.
#[tokio::test]
async fn a_follow_that_cant_start_ends_the_stream() {
    let (ending, out, err, _) = streamed(async |fake, _| {
        assert!(fake.send(tail_page(vec![line(1, "a")])));
        assert!(fake.send(Event::Notice(Notice::CantFollow("no watches".into()))));
        assert!(fake.send(Event::Followed(vec![line(2, "late")])));
    })
    .await;
    assert_eq!(ending, Err("can't follow the log: no watches".to_owned()));
    assert_eq!(out, "a\n");
    assert_eq!(err, "");
}

/// A source that goes is an error, not a stream waiting forever.
#[tokio::test]
async fn a_source_that_stops_ends_the_stream() {
    let (ending, out, _, _) = streamed(async |fake, _| {
        assert!(fake.send(Event::Followed(vec![line(1, "a")])));
        // The fake holds the stream's sender: dropping it closes the
        // channel.
        let (_, gone) = fake_source(Outbox::new(
            mpsc::unbounded_channel().0,
            Arc::new(Notify::new()),
            Generation::default(),
        ));
        drop(std::mem::replace(fake, gone));
    })
    .await;
    assert_eq!(ending, Err("the log's source stopped".to_owned()));
    assert_eq!(out, "a\n");
}

/// sb-host's names come without `.service`; a dotted one is still a
/// service (the journal's rule would read `a.b` as a full unit name).
#[test]
fn a_listed_name_is_its_service_unit() {
    assert_eq!(
        unit_of("saltbox_managed_app").expect("a unit").as_str(),
        "saltbox_managed_app.service"
    );
    assert_eq!(
        unit_of("saltbox_managed_remote.example")
            .expect("a unit")
            .as_str(),
        "saltbox_managed_remote.example.service"
    );
    std::assert_matches!(unit_of("bad name"), Err(_));
}

/// cli-L5: a restore that failed after Ctrl-C is still an error; the
/// screens' own error comes first.
#[test]
fn a_failed_restore_wins_over_any_ending() {
    let failed = || io::Error::other("restore");
    let ended_with = |ending, left| ended(ending, left).map_err(|e| e.to_string());
    assert_eq!(
        ended_with(Ok(Ending::Interrupted), Err(failed())),
        Err("restore".to_owned())
    );
    assert_eq!(
        ended_with(Err(io::Error::other("draw")), Err(failed())),
        Err("draw".to_owned())
    );
    assert_eq!(
        ended_with(Ok(Ending::Interrupted), Ok(())),
        Ok(Ending::Interrupted)
    );
    assert_eq!(ended_with(Ok(Ending::Quit), Ok(())), Ok(Ending::Quit));
}
