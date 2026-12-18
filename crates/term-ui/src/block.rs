//! The runner's live block (term-ui spec, "Live block"; decision 15): a
//! command's own text drawn in place of the step tree, through
//! `console_static_text` 0.9.0
//! (<https://docs.rs/console_static_text/0.9.0/console_static_text/>),
//! the live text of Deno's CLI
//! (<https://docs.rs/crate/deno/2.8.3/source/util/draw_thread.rs>).
//!
//! The crate does the drawing: no line is padded, a size change wraps
//! the last frame at the new width to count the rows it takes before
//! moving up over them, a frame taller than the screen loses its top
//! rows, and a frame whose lines are the same as the last's writes
//! nothing. The size is passed in at every frame (`render_with_size`),
//! so its `sized` feature (atty, `terminal_size`) stays off. What is ours:
//! when a frame is drawn, the synchronized update around it (crossterm's
//! `BeginSynchronizedUpdate`, DEC 2026), the hand-over to stdout
//! ([`BlockArea::suspend`]) and the endings.
//!
//! Why not the tree's indicatif area: indicatif pads each line to the
//! width and moves up by its line count, so a narrowing on a terminal
//! that rewraps doubles its rows and leaves copies (measured in tmux
//! 3.2a), and it stops drawing at the screen's height, cutting the
//! bottom, where the row being measured is. Why not ratatui's inline
//! viewport (0.30.2): it clears the whole screen on a narrowing, and
//! crossterm's cursor query goes to stdout, into a pipe (term-ui spec,
//! decision 15).

use std::io::Write;
use std::sync::LazyLock;
use std::time::Duration;

use console_static_text::{ConsoleSize, ConsoleStaticText};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use sb_cli_core::cancel::Shutdown;

/// How often a block's frame moves: `console_static_text`'s own example
/// and Deno's draw thread both draw every 120 ms (the tree's spinner
/// keeps its 80 ms). The bytes a run sends follow it, since a frame
/// whose lines didn't change writes nothing.
pub(crate) const BLOCK_FRAME: Duration = Duration::from_millis(120);

/// What a block's render gets at each frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockFrame {
    /// The screen's width, which the text should fit.
    pub width: usize,
    /// The screen's rows: a taller text loses its top rows.
    pub rows: usize,
    /// Whether colour is on (stderr's choice).
    pub colour: bool,
    /// The spinner's glyph for this frame, the tree's spinner.
    pub spinner: &'static str,
    /// Whether a signal interrupted the run: the last frame, kept on
    /// the screen, should say so.
    pub interrupted: bool,
}

type Render = Box<dyn FnMut(&BlockFrame) -> String + Send>;

/// A live block's text, rendered at each frame (term-ui decision 15):
/// for [`crate::Runner::start_block`].
pub struct Block {
    render: Render,
    #[cfg(any(test, feature = "testing"))]
    screen: Option<Screen>,
}

impl Block {
    /// A block whose text `render` gives at each frame, its lines split
    /// at `\n`, each fitting the frame's width.
    pub fn new(render: impl FnMut(&BlockFrame) -> String + Send + 'static) -> Self {
        Self {
            render: Box::new(render),
            #[cfg(any(test, feature = "testing"))]
            screen: None,
        }
    }

    /// Drawn on `screen` instead of stderr, always live, its spinner
    /// standing still (term-ui's `testing` feature).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn on(self, screen: Screen) -> Self {
        Self {
            screen: Some(screen),
            ..self
        }
    }

    /// Its test screen, if it has one.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn screen(&self) -> Option<&Screen> {
        self.screen.as_ref()
    }
}

impl std::fmt::Debug for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Block").finish_non_exhaustive()
    }
}

/// Where a block draws.
enum Sink {
    Stderr,
    #[cfg(any(test, feature = "testing"))]
    Screen(Screen),
}

/// A live block being drawn (the runner's block mode).
pub(crate) struct BlockArea {
    text: ConsoleStaticText,
    render: Render,
    sink: Sink,
    shutdown: Shutdown,
    colour: bool,
    /// Frame ticks so far: the spinner's glyph moves once a tick.
    ticks: usize,
    /// The size the last frame tick found: a tick that finds another
    /// waits for the next, as the crate's example and Deno debounce a
    /// resize.
    seen: Option<ConsoleSize>,
}

/// A `ConsoleStaticText` that is always given its size.
fn static_text() -> ConsoleStaticText {
    ConsoleStaticText::new(|| ConsoleSize {
        cols: None,
        rows: None,
    })
}

/// The spinner's glyph after `ticks` frame ticks: the tree's spinner,
/// a glyph a tick.
fn spinner(ticks: usize) -> &'static str {
    crate::tree::SPINNER[ticks % crate::tree::SPINNER.len()]
}

/// `command`'s escape sequence.
fn ansi(command: &impl crossterm::Command) -> String {
    let mut text = String::new();
    // Writing to a String can't fail.
    let _ = command.write_ansi(&mut text);
    text
}

/// Cached DEC 2026 synchronized-update start sequence (crossterm's
/// <https://docs.rs/crossterm/0.29.0/crossterm/terminal/struct.BeginSynchronizedUpdate.html>).
static BEGIN_SYNC: LazyLock<String> = LazyLock::new(|| ansi(&BeginSynchronizedUpdate));

/// Cached DEC 2026 synchronized-update end sequence (crossterm's
/// <https://docs.rs/crossterm/0.29.0/crossterm/terminal/struct.EndSynchronizedUpdate.html>).
static END_SYNC: LazyLock<String> = LazyLock::new(|| ansi(&EndSynchronizedUpdate));

impl BlockArea {
    /// `block` drawn on stderr (or its test screen), colour as `colour`
    /// says, the interruption read from `shutdown`.
    pub(crate) fn new(block: Block, shutdown: &Shutdown, colour: bool) -> Self {
        #[cfg(any(test, feature = "testing"))]
        let sink = block.screen.map_or(Sink::Stderr, Sink::Screen);
        #[cfg(not(any(test, feature = "testing")))]
        let sink = Sink::Stderr;
        Self {
            text: static_text(),
            render: block.render,
            sink,
            shutdown: shutdown.clone(),
            colour,
            ticks: 0,
            seen: None,
        }
    }

    /// Whether it draws on stderr (else on a test screen).
    pub(crate) fn on_stderr(&self) -> bool {
        matches!(self.sink, Sink::Stderr)
    }

    /// The screen's size now: stderr's (console's `size_checked`, as
    /// the tree's), else 24 x 80; or the test screen's.
    fn size(&self) -> ConsoleSize {
        let (rows, cols) = match &self.sink {
            Sink::Stderr => console::Term::stderr().size_checked().unwrap_or((24, 80)),
            #[cfg(any(test, feature = "testing"))]
            Sink::Screen(screen) => screen.size(),
        };
        ConsoleSize {
            cols: Some(cols),
            rows: Some(rows),
        }
    }

    /// Whether a signal interrupted the run.
    pub(crate) fn interrupted(&self) -> bool {
        self.shutdown.interrupted()
    }

    /// The frame's text at `size`.
    fn render(&mut self, size: ConsoleSize) -> String {
        let spinner = match self.sink {
            Sink::Stderr => spinner(self.ticks),
            #[cfg(any(test, feature = "testing"))]
            Sink::Screen(_) => crate::tree::SPINNER[0],
        };
        let frame = BlockFrame {
            width: size.cols.map_or(80, usize::from),
            rows: size.rows.map_or(24, usize::from),
            colour: self.colour,
            spinner,
            interrupted: self.interrupted(),
        };
        // As every line term-ui draws from text it is given (term-ui spec,
        // "Escape handling"): only SGR kept, and only when the profile
        // keeps codes; console_static_text writes what it gets.
        let text = (self.render)(&frame);
        let codes = crate::keeps_codes(self.colour, sb_cli_core::theme::current().profile());
        crate::DisplayText::from_bytes(text.as_bytes(), codes)
            .as_str()
            .to_owned()
    }

    /// What to write for the frame at `size`: none when its lines are
    /// the last frame's.
    fn frame(&mut self, size: ConsoleSize) -> Option<String> {
        let text = self.render(size);
        self.text.render_with_size(&text, size)
    }

    /// Draw a frame now.
    pub(crate) fn draw(&mut self) {
        let size = self.size();
        if let Some(frame) = self.frame(size) {
            self.write(&synchronized(&frame));
        }
    }

    /// A frame tick: a frame, unless the size changed since the last
    /// tick (then the next tick draws, at the size it settled on).
    pub(crate) fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        let size = self.size();
        let settled = self.seen.is_none_or(|seen| seen == size);
        self.seen = Some(size);
        if settled {
            self.draw();
        }
    }

    /// Clear the block, run `f` (which writes on stdout), and draw the
    /// block again, in one synchronized update, so the hand-over never
    /// shows a blank frame: the crate's own example of text logged above
    /// it, `render_clear_with_size`, the text, then `render_with_size`
    /// (<https://docs.rs/crate/console_static_text/0.9.0/source/examples/logging_text_above.rs>);
    /// indicatif's `MultiProgress::suspend` for the tree. Should `f`
    /// panic, the update is still ended.
    pub(crate) fn suspend<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let size = self.size();
        let clear = self.text.render_clear_with_size(size).unwrap_or_default();
        let text = [BEGIN_SYNC.as_str(), &clear].concat();
        self.write(&text);
        let result = {
            let _end = EndOnPanic(&self.sink);
            f()
        };
        // What `f` wrote reaches the terminal before the block again.
        let _ = std::io::stdout().flush();
        let mut text = self.frame(size).unwrap_or_default();
        text.push_str(&END_SYNC);
        self.write(&text);
        result
    }

    /// Clear the block (a pause below, the happy end).
    pub(crate) fn clear(&mut self) {
        if let Some(text) = self.text.render_clear_with_size(self.size()) {
            self.write(&text);
        }
    }

    /// Draw the last frame and leave it, the cursor on the line below
    /// it (an interrupted end). Recorded for the blank line at
    /// the end (cli-core's `tail`).
    pub(crate) fn keep(&mut self) {
        let size = self.size();
        let text = self.render(size);
        let mut out = self.text.render_with_size(&text, size).unwrap_or_default();
        if !text.is_empty() {
            out.push_str("\r\n");
            let mut kept = text.trim_end_matches('\n').to_owned();
            kept.push('\n');
            sb_cli_core::tail::note(sb_cli_core::tail::Stream::Stderr, kept.as_bytes());
        }
        self.write(&synchronized(&out));
        self.text = static_text();
    }

    /// Lines printed below what is drawn (the tree of a failed run), as
    /// the runner prints a plain line: through anstream, recorded for the
    /// blank line at the end.
    pub(crate) fn print(&mut self, lines: &[String]) {
        for line in lines {
            match &self.sink {
                Sink::Stderr => {
                    let _ = writeln!(sb_cli_core::tail::stderr(), "{line}");
                }
                #[cfg(any(test, feature = "testing"))]
                Sink::Screen(screen) => screen.feed(format!("{line}\r\n").as_bytes(), false),
            }
        }
    }

    fn write(&mut self, text: &str) {
        self.sink.write(text);
    }
}

impl Sink {
    fn write(&self, text: &str) {
        match self {
            Sink::Stderr => {
                // Nothing better to do if stderr fails; the run goes on.
                let mut err = std::io::stderr().lock();
                let _ = err.write_all(text.as_bytes());
                let _ = err.flush();
            }
            #[cfg(any(test, feature = "testing"))]
            Sink::Screen(screen) => screen.feed(text.as_bytes(), true),
        }
    }
}

/// Ends the synchronized update [`BlockArea::suspend`] began when its
/// closure panics, so the terminal isn't left waiting for its end.
struct EndOnPanic<'a>(&'a Sink);

impl Drop for EndOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.write(&END_SYNC);
        }
    }
}

/// `frame` in one synchronized update, so a terminal that knows DEC
/// 2026 shows it whole (crossterm's commands,
/// <https://docs.rs/crossterm/0.29.0/crossterm/terminal/struct.BeginSynchronizedUpdate.html>).
fn synchronized(frame: &str) -> String {
    [BEGIN_SYNC.as_str(), frame, END_SYNC.as_str()].concat()
}

/// A test screen for a live block (term-ui's `testing` feature): vt100,
/// a terminal that cuts its lines on a resize rather than rewrapping
/// them, as xterm and the Linux console do. Other output (a command's
/// stdout) is written to it as `Write`. Why not indicatif's
/// `InMemoryTerm`, already the tree's test screen: it can't be resized
/// and keeps no scrollback (indicatif 0.18.6 `in_memory.rs` makes its
/// parser with none), and the resize and copy tests need both.
#[cfg(any(test, feature = "testing"))]
#[derive(Clone)]
pub struct Screen(std::sync::Arc<std::sync::Mutex<ScreenState>>);

#[cfg(any(test, feature = "testing"))]
struct ScreenState {
    parser: vt100::Parser,
    /// What the block wrote.
    block: Vec<u8>,
    colour: bool,
}

#[cfg(any(test, feature = "testing"))]
impl Screen {
    /// A screen `rows` high and `cols` wide, colour off, with 1000 rows
    /// of scrollback.
    ///
    /// # Panics
    ///
    /// When `rows` or `cols` is 0: vt100 takes neither
    /// (<https://docs.rs/vt100/0.18.1/vt100/struct.Parser.html#method.new>).
    #[must_use]
    pub fn new(rows: u16, cols: u16) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(ScreenState {
            parser: vt100::Parser::new(nonzero(rows), nonzero(cols), 1000),
            block: Vec::new(),
            colour: false,
        })))
    }

    /// The same, colour on.
    #[must_use]
    pub fn coloured(self) -> Self {
        self.state().colour = true;
        self
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ScreenState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether colour is on.
    pub(crate) fn colour(&self) -> bool {
        self.state().colour
    }

    /// The screen's rows and columns.
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        let (rows, cols) = self.state().parser.screen().size();
        (rows.get(), cols.get())
    }

    /// Resize it, as a terminal resized: vt100 keeps each row's cells,
    /// cutting them at a narrower width. Since 0.18 a lower screen drops
    /// rows below the cursor first, then moves its top rows into the
    /// scrollback, and a taller one takes them back, as xterm does
    /// (vt100's `CHANGELOG.md`, `Screen::set_size`).
    ///
    /// # Panics
    ///
    /// When `rows` or `cols` is 0, as [`Screen::new`].
    pub fn resize(&self, rows: u16, cols: u16) {
        self.state()
            .parser
            .screen_mut()
            .set_size(nonzero(rows), nonzero(cols));
    }

    fn feed(&self, bytes: &[u8], block: bool) {
        let mut state = self.state();
        state.parser.process(bytes);
        if block {
            state.block.extend_from_slice(bytes);
        }
    }

    /// The bytes the block wrote so far.
    #[must_use]
    pub fn block_bytes(&self) -> usize {
        self.state().block.len()
    }

    /// What the block wrote so far.
    #[must_use]
    pub fn block_written(&self) -> Vec<u8> {
        self.state().block.clone()
    }

    /// The visible rows, each without its trailing spaces.
    #[must_use]
    pub fn rows(&self) -> Vec<String> {
        let state = self.state();
        let cols = state.parser.screen().size().1.get();
        state
            .parser
            .screen()
            .rows(0, cols)
            .map(|row| row.trim_end().to_owned())
            .collect()
    }

    /// The scrollback and the visible rows, oldest first, each without
    /// its trailing spaces.
    #[must_use]
    pub fn history(&self) -> Vec<String> {
        let mut state = self.state();
        let cols = state.parser.screen().size().1.get();
        state.parser.screen_mut().set_scrollback(usize::MAX);
        let mut lines = Vec::new();
        for back in (1..=state.parser.screen().scrollback()).rev() {
            state.parser.screen_mut().set_scrollback(back);
            if let Some(row) = state.parser.screen().rows(0, cols).next() {
                lines.push(row.trim_end().to_owned());
            }
        }
        state.parser.screen_mut().set_scrollback(0);
        lines.extend(
            state
                .parser
                .screen()
                .rows(0, cols)
                .map(|row| row.trim_end().to_owned()),
        );
        lines
    }

    /// The cursor's row and column.
    #[must_use]
    pub fn cursor(&self) -> (u16, u16) {
        self.state().parser.screen().cursor_position()
    }
}

/// A screen side as vt100 takes it: 0 rows or columns never made a
/// screen (vt100 0.18 refuses them by type, its `CHANGELOG.md`; before,
/// they panicked inside it).
#[cfg(any(test, feature = "testing"))]
pub(crate) fn nonzero(side: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(side).expect("a screen side of at least 1")
}

#[cfg(any(test, feature = "testing"))]
impl Write for Screen {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // A terminal's own line discipline turns `\n` into `\r\n`.
        let text = String::from_utf8_lossy(buf).replace('\n', "\r\n");
        self.feed(text.as_bytes(), false);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Screen").field(&self.size()).finish()
    }
}

#[cfg(test)]
mod tests;
