//! sb's full-screen screens (capability map, `tui`; docs/specs/tui.md).
//!
//! The groundwork (the tui spec's slice 0): terminal setup and restore,
//! chained with cli-core's restore hook and panic path, and the async
//! event loop every screen runs on ([`Tui`] and [`App`]).
//!
//! The parts of slice 1 with no screen: the log-source protocol and the
//! journal adapter ([`source`]), and the service status rule
//! ([`status`]); then the viewer ([`viewer`]) and its lines ([`line`]),
//! the picker ([`picker`]) and `sb logs`' screens ([`logs`]), with the
//! inline fallback when stdout isn't a terminal ([`inline`]). And the
//! announcements' inline form ([`markdown`]) and their viewer
//! ([`announcements`]), for ops' `update` and `sb announcements`. And
//! `sb edit`'s picker ([`edit_picker`]) and `sb fact`'s page ([`fact`]).

mod ahead;
pub mod announcements;
mod columns;
pub mod edit_picker;
pub mod fact;
pub(crate) mod hints;
pub mod line;
pub mod markdown;
mod paste;
pub mod picker;
pub mod restore;
mod resume;
mod search;
pub mod source;
mod split;
pub mod status;
mod stream;
mod term;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod viewer;

use std::fs::File;
use std::io;
use std::sync::Arc;

use jiff::Timestamp;
use sb_cli_core::cancel::Shutdown;
use sb_cli_core::exit;
use sb_cli_core::tail;
use sb_cli_core::theme::Theme;
use sb_docker::connect::Daemon;
use sb_docker::ps::Row as ContainerRow;
use sb_host::journal::{Journal, Uid, UnitName};
use sb_host::systemd::{Service, Systemd, default_filters};
use sb_term_ui::DisplayText;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

pub use term::{App, Ending, Flow, Tui, raise_open_files};

use crate::line::Format;
use crate::picker::{Choice, ListServices, Picker};
use crate::source::{Event, Generation, Notice, Outbox, Request, SourceHandle};
use crate::viewer::{Kind, Leave, Viewer};

/// What `sb logs` shows: the services and containers listed before the
/// screen, the run's one journal (tui spec, "Sources": one `Journal::open`
/// per run) and its Docker daemon.
#[derive(Debug)]
pub struct Logs {
    /// The services, with the journal their logs are read from.
    pub services: Services,
    pub docker: Docker,
    /// The run's theme: the screens' roles and the log spans' profile.
    pub theme: Theme,
    /// The zone line times are shown in (`line::local_zone`).
    pub zone: jiff::tz::TimeZone,
}

/// The services listed, and where their logs are read.
#[derive(Debug)]
pub struct Services {
    pub list: Vec<Service>,
    pub journal: Journal,
    /// The systemd-coredump user's uid for the unit queries, if it
    /// resolved (sb-host's `coredump_uid`).
    pub coredump_uid: Option<Uid>,
}

/// The containers listed before the screen, or why Docker couldn't be
/// reached (tui spec, "First load before the screen").
#[derive(Debug)]
pub enum Docker {
    Listed {
        daemon: Arc<Daemon>,
        rows: Vec<ContainerRow>,
    },
    /// `sb logs` opens without containers, the section's one row saying
    /// why.
    Unreachable(String),
}

/// The logs commands' screens (tui spec, "The picker" and "The
/// viewer"): the picker, and the viewer of the source chosen in it,
/// until `q` (the picker's Esc too), Ctrl-C or the run's token. Esc in
/// the viewer goes back to the picker, its source stopped (the handle's
/// drop). The Containers section is kept live meanwhile.
///
/// # Errors
///
/// The I/O error when the screen can't be set up, drawn or read, or
/// can't be restored. A failure to restore is reported whatever the
/// ending, Ctrl-C's included (cli-L5: a requested exit code mustn't hide
/// a real error).
pub async fn logs(shutdown: &Shutdown, logs: Logs) -> anyhow::Result<Ending> {
    let mut tui = Tui::enter(shutdown)?;
    let shown = screens(&mut tui, logs, shutdown.token()).await;
    let left = tui.leave().await;
    tracing::info!(ending = ?shown.as_ref().ok(), "logs screen closed");
    Ok(ended(shown, left)?)
}

/// The inline fallback (tui spec, "The inline fallback"): the picker on
/// `tty` (`/dev/tty`, stdout not being a terminal), then, once the screen
/// is gone, the chosen log on stdout: the newest lines, then new ones as
/// they come, each in `stream`'s theme (the run's colour choice for
/// stdout), until the run's token (Ctrl-C, now a signal, or SIGTERM) or
/// the reader goes. The source's notices go to stderr.
///
/// # Errors
///
/// As [`logs`] for the picker; then a failed write to stdout or stderr,
/// as cli-core's `OutputError` (a broken pipe is its quiet exit), or a
/// follow that can't start (`can't follow the log: <cause>`): the stream
/// would wait for nothing.
pub async fn inline(
    shutdown: &Shutdown,
    logs: Logs,
    tty: File,
    stream: Theme,
) -> anyhow::Result<Ending> {
    let token = shutdown.token();
    let mut tui = Tui::on_tty(shutdown, tty)?;
    let zone = logs.zone.clone();
    let mut screens = Screens::new(&tui, logs, token.clone());
    let picked = screens.pick(&mut tui).await;
    let left = tui.leave().await;
    tracing::info!(ending = ?picked.as_ref().ok().map(|p| p.0), "logs picker closed");
    let (ending, choice) = ended(picked, left)?;
    let Some(choice) = choice else {
        return Ok(ending);
    };
    let (name, kind, open) = screens.source(choice)?;
    // The picker's watch and refresh end with it.
    drop(screens);
    let word = kind.word();
    tracing::info!(kind = word, name, "source opened");
    let format = Format::new(zone, stream);
    // Recorded for the blank line at the end (cli-core's `tail`). Each
    // written through its descriptor, which the run's cancel ends while
    // nothing reads it (`stream::Paced`); stderr too, which may be the
    // same pipe (`2>&1`).
    let mut out = io::BufWriter::new(tail::Tracked::stdout(stream::Paced::new(
        rustix::stdio::stdout(),
        token.clone(),
    )));
    let mut err = tail::Tracked::stderr(stream::Paced::new(rustix::stdio::stderr(), token.clone()));
    // A watch that can't start (no descriptor left) leaves the stream to
    // see the reader go at its next write, as before the watch.
    let mut watch = exit::ReaderGone::stdout()
        .inspect_err(|e| tracing::warn!(error = %e, "stdout's reader can't be watched"))
        .ok();
    let gone = async {
        match watch.as_mut() {
            Some(watch) => watch.wait().await,
            None => std::future::pending().await,
        }
    };
    let ending = stream_log(open, &format, &token, gone, &mut out, &mut err).await;
    // The error too: a gone reader's quiet 141 shows nothing on screen.
    tracing::info!(
        kind = word,
        name,
        ending = ?ending.as_ref().map_err(|e| format!("{e:#}")),
        "stream ended"
    );
    ending
}

/// How a source is opened on an [`Outbox`].
type Open = Box<dyn FnOnce(Outbox) -> SourceHandle>;

/// The picker with what its choices are opened from: the run's journal,
/// the daemon and the Containers section's watch (held for the screens'
/// life: its drop ends the watch).
struct Screens {
    picker: Picker,
    journal: Arc<Journal>,
    coredump_uid: Option<Uid>,
    daemon: Option<Arc<Daemon>>,
    _watcher: Option<source::docker::Watcher>,
    format: Format,
}

impl Screens {
    /// The picker of `logs` on `tui`; `token` is the run's.
    fn new(tui: &Tui, logs: Logs, token: CancellationToken) -> Self {
        let now = Timestamp::now();
        let services = logs.services;
        // The list is read again every 5 s while the picker shows (tui
        // spec, "Live updates").
        let mut picker = Picker::new(&services.list, now, logs.theme.clone())
            .with_refresh(list_services(token), tui.waker());
        let (daemon, watcher) = match logs.docker {
            Docker::Listed { daemon, rows } => {
                let (watcher, updates) = source::docker::watch(Arc::clone(&daemon), tui.waker());
                picker = picker.with_containers(&rows, now).with_updates(updates);
                (Some(daemon), Some(watcher))
            }
            Docker::Unreachable(cause) => {
                picker = picker.with_unreachable(&cause);
                (None, None)
            }
        };
        Self {
            picker,
            journal: Arc::new(services.journal),
            coredump_uid: services.coredump_uid,
            daemon,
            _watcher: watcher,
            format: Format::new(logs.zone, logs.theme),
        }
    }

    /// The picker on `tui` until it ends: the source chosen when it quit
    /// with one.
    async fn pick(&mut self, tui: &mut Tui) -> io::Result<(Ending, Option<Choice>)> {
        // A list that came while the viewer showed: the viewer took the
        // wake it came with.
        self.picker.wake();
        let ending = tui.run(&mut self.picker).await?;
        let choice = match ending {
            Ending::Quit => self.picker.take_choice(),
            Ending::Interrupted | Ending::Cancelled => None,
        };
        Ok((ending, choice))
    }

    /// The chosen source's name and kind, and how it is opened.
    fn source(&self, choice: Choice) -> io::Result<(String, Kind, Open)> {
        Ok(match choice {
            Choice::Service(name) => {
                // A name the journal's rule refuses can't be read;
                // systemd's own names all pass.
                let unit = unit_of(&name).map_err(io::Error::other)?;
                let journal = Arc::clone(&self.journal);
                let coredump_uid = self.coredump_uid;
                let open: Open =
                    Box::new(move |o| source::spawn_journal(journal, &unit, coredump_uid, o));
                (name, Kind::Service, open)
            }
            Choice::Container(container) => {
                let daemon = self
                    .daemon
                    .clone()
                    .ok_or_else(|| io::Error::other("no daemon"))?;
                let name = container.name.clone();
                let open: Open = Box::new(move |o| source::spawn_docker(daemon, container, o));
                (name, Kind::Container, open)
            }
        })
    }
}

/// The picker and the viewers, in turn, on `tui`; `token` is the run's.
async fn screens(tui: &mut Tui, logs: Logs, token: CancellationToken) -> io::Result<Ending> {
    let mut screens = Screens::new(tui, logs, token);
    loop {
        let (ending, choice) = screens.pick(tui).await?;
        let Some(choice) = choice else {
            return Ok(ending);
        };
        let (name, kind, open) = screens.source(choice)?;
        let word = kind.word();
        tracing::info!(kind = word, name, "source opened");
        let mut viewer = Viewer::open(&name, kind, screens.format.clone(), tui.waker(), open);
        let ending = tui.run(&mut viewer).await;
        let leave = viewer.leave();
        drop(viewer);
        tracing::info!(kind = word, name, "source closed");
        match (ending?, leave) {
            (Ending::Quit, Some(Leave::Back)) => {}
            (ending, _) => return Ok(ending),
        }
    }
}

/// The inline stream: the source `open` opens, its tail and then its
/// follow written to `out` line by line in `format`, its notices to
/// `err`, until `token` is cancelled ([`Ending::Cancelled`]) or `out`'s
/// reader goes: at a failed write, or when `gone` resolves (cli-core's
/// `ReaderGone`, with no new line needed; tui spec, "The inline
/// fallback"), both cli-core's output error, the quiet 141. `gone` is
/// pinned once and polled by reference on every pass, tokio's way to keep
/// one future across `select!` calls
/// (<https://docs.rs/tokio/1.54.1/tokio/macro.select.html>, "passing a
/// reference to the future"). The events
/// come from the channel itself (tokio's `recv`,
/// <https://docs.rs/tokio/1.54.1/tokio/sync/mpsc/struct.UnboundedReceiver.html#method.recv>),
/// so a source that ends is seen; the screen's wake isn't needed here.
/// A write that ends because the run was cancelled while nothing read
/// the stream (`stream::Paced`) ends it as [`Ending::Cancelled`] too.
async fn stream_log(
    open: Open,
    format: &Format,
    token: &CancellationToken,
    gone: impl Future<Output = exit::OutputError>,
    out: &mut impl io::Write,
    err: &mut impl io::Write,
) -> anyhow::Result<Ending> {
    let mut gone = std::pin::pin!(gone);
    let (tx, mut events) = mpsc::unbounded_channel();
    let source = open(Outbox::new(
        tx,
        Arc::new(Notify::new()),
        Generation::default(),
    ));
    source.send(Request::Tail);
    source.send(Request::Follow(true));
    loop {
        let tagged = tokio::select! {
            biased;
            () = token.cancelled() => return Ok(Ending::Cancelled),
            gone = &mut gone => return Err(gone.into()),
            tagged = events.recv() => tagged,
        };
        let Some(first) = tagged else {
            anyhow::bail!("the log's source stopped");
        };
        // Every event waiting, then one flush.
        let waiting = std::iter::from_fn(|| events.try_recv().ok());
        match write_events(std::iter::once(first).chain(waiting), format, out, err) {
            Ok(None) => {}
            Ok(Some(cause)) => anyhow::bail!("can't follow the log: {cause}"),
            Err(err) if stream::cancelled(&err) => return Ok(Ending::Cancelled),
            Err(err) => return Err(exit::output_error(err).into()),
        }
    }
}

/// `events` written in order, then stdout flushed: the cause when the
/// follow can't start (stdout flushed first, the events after it left).
fn write_events(
    events: impl Iterator<Item = source::Tagged>,
    format: &Format,
    out: &mut impl io::Write,
    err: &mut impl io::Write,
) -> io::Result<Option<String>> {
    // One buffer for every line's bytes (`stream::write_line`).
    let mut text = Vec::new();
    for tagged in events {
        match tagged.event {
            Event::Page { lines, .. } | Event::Followed(lines) => {
                for line in &lines {
                    stream::write_line(out, line, format, &mut text)?;
                }
            }
            // The stream asks for no search.
            Event::Found { .. } => {}
            Event::Notice(Notice::CantFollow(cause)) => {
                out.flush()?;
                return Ok(Some(cause));
            }
            Event::Notice(notice) => {
                // stdout's lines first, so the notice falls in order.
                out.flush()?;
                // One write, so a cancel doesn't cut it (`stream::write_line`).
                let shown = DisplayText::from_bytes(notice.to_string().as_bytes(), false);
                err.write_all(format!("{}\n", shown.as_str()).as_bytes())?;
            }
        }
    }
    out.flush()?;
    Ok(None)
}

/// The picker's 5 s read of the services: sb-host's list with the
/// default filters, as before the screen, ended by the run's `token`.
fn list_services(token: CancellationToken) -> ListServices {
    Box::new(move || {
        let token = token.clone();
        Box::pin(async move {
            Systemd::new()
                .services(&default_filters(), &token)
                .await
                .map_err(|err| err.to_string())
        })
    })
}

/// The unit of a service sb-host listed as `name` (without `.service`,
/// so a dotted name is still the service's, as sb-host's `show` names it).
fn unit_of(name: &str) -> Result<UnitName, sb_host::journal::QueryError> {
    UnitName::new(&format!("{name}.service"))
}

/// How a run of the screens ended, once the terminal is restored: the
/// screens' error first, then the restore's, then the ending.
fn ended<T>(ending: io::Result<T>, left: io::Result<()>) -> io::Result<T> {
    let ending = ending?;
    left?;
    Ok(ending)
}

#[cfg(test)]
mod tests {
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
            let mut out =
                io::BufWriter::new(tail::Tracked::stdout(stream::Paced::new(writer, token)));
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
}
