//! The task runner (term-ui spec, "Runner API", approved at Checkpoint A):
//! one tree of steps on stderr, live on a terminal and plain otherwise.
//!
//! Live drawing is proto-runner's measured no-blink technique: one
//! indicatif bar holds the whole live area and is redrawn in place
//! (`MultiProgress::set_move_cursor`), finished lines go above it with
//! `MultiProgress::println`, and the area never shrinks while running
//! (amended decision 2; <https://docs.rs/indicatif/0.18.6/indicatif/struct.MultiProgress.html#method.set_move_cursor>).
//! A tokio task drives the spinner frames (amended decision 4). Why not
//! indicatif's steady tick: its `{spinner}` is one per bar, and one bar
//! here holds several spinners and per-step times inside `{msg}`, which a
//! steady tick wouldn't recompute; rendering the tree from a
//! `ProgressStyle::with_key` callback would need the shared state locked
//! from inside indicatif's draw while callers of `set_message` hold it.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use sb_cli_core::cancel::{CancellationToken, RestoreHook, Shutdown};
use sb_cli_core::exit::{Exit, quiet_exit, shown_chain};
use sb_cli_core::log::{RunLog, WITHHELD};
use sb_cli_core::theme::{self, Role};

use tokio::task::JoinSet;
use tracing::Instrument;

use crate::block::{BLOCK_FRAME, Block, BlockArea};
use crate::carry::Open;
use crate::child::ChildFailure;
use crate::rows::Rows;
use crate::style::paint;
use crate::text::DisplayText;
use crate::tree::{Draw, Status, Tree};
use crate::tty::Saved;

/// How often the spinner moves (proto-runner's reviewed pace).
const FRAME: Duration = Duration::from_millis(80);

/// A step's words: running, done, and (optional) failure, as sb-go's
/// Running/Success/Failure. "stopped", "interrupted" and "sub-step
/// failed" are shown after the running label; ✗ shows the failure label,
/// else the running label.
#[derive(Clone, Debug)]
pub struct Labels {
    pub(crate) running: String,
    pub(crate) done: String,
    pub(crate) failure: Option<String>,
    pub(crate) transient: bool,
}

impl Labels {
    pub fn new(running: impl Into<String>, done: impl Into<String>) -> Self {
        Self {
            running: running.into(),
            done: done.into(),
            failure: None,
            transient: false,
        }
    }

    /// A step shown only while it runs (the maintainer, 2026-11-14; term-ui
    /// spec, decision 12). A run with transient steps holds each finished
    /// step, and plain, each line, until it ends. Then, if every step
    /// succeeded, the transient ones and everything under them leave the
    /// tree, and the title is printed only with a line that stays, so a
    /// run of transient steps leaves nothing on the screen; if any step
    /// failed, was interrupted or was stopped, the whole tree is printed
    /// as any run's. Logged as every step is. Why not indicatif's
    /// `ProgressBar::finish_and_clear` on a bar of its own: the live area
    /// is one bar holding the whole tree (the module doc), and a bar
    /// removed would shrink the area, which indicatif's cursor-moving
    /// redraw doesn't clear (`Area::draw`).
    #[must_use]
    pub fn transient(self) -> Self {
        Self {
            transient: true,
            ..self
        }
    }

    #[must_use]
    pub fn failure(self, failure: impl Into<String>) -> Self {
        Self {
            failure: Some(failure.into()),
            ..self
        }
    }
}

/// How and where the runner draws.
#[derive(Debug, Default)]
pub struct Options {
    /// Where to draw: stderr by default.
    pub target: Target,
}

/// Where the runner draws.
#[derive(Clone, Debug, Default)]
pub enum Target {
    #[default]
    Stderr,
    /// An in-memory screen of a fixed size, colour on or off, for the
    /// snapshot tests: indicatif's `InMemoryTerm`, only in tests or with
    /// term-ui's `testing` feature, so vt100 never ships in sb.
    #[cfg(any(test, feature = "testing"))]
    InMemory {
        term: indicatif::InMemoryTerm,
        colour: bool,
    },
}

/// The live area: one bar redrawn in place, never shrinking.
struct Area {
    multi: MultiProgress,
    bar: ProgressBar,
    tallest: usize,
}

impl Area {
    fn new(target: ProgressDrawTarget) -> Self {
        let multi = MultiProgress::with_draw_target(target);
        multi.set_move_cursor(true);
        let style = ProgressStyle::with_template("{msg}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner());
        let bar = multi.add(ProgressBar::new_spinner().with_style(style));
        Self {
            multi,
            bar,
            tallest: 0,
        }
    }

    fn draw(&mut self, printed: &[String], live: &[String]) {
        // One `println` for the lines (it splits them itself), so the
        // tree printed at the run's end redraws the area once, not once
        // per line (indicatif 0.18.6 `MultiState::println`,
        // <https://docs.rs/indicatif/0.18.6/indicatif/struct.MultiProgress.html#method.println>).
        // Nothing better to do if stderr fails; the run goes on.
        // `str::lines` drops one trailing empty line, so a last empty line
        // gets its own newline.
        if !printed.is_empty() {
            let mut text = printed.join("\n");
            if printed.last().is_some_and(String::is_empty) {
                text.push('\n');
            }
            let _ = self.multi.println(&text);
            // What is printed for good, recorded for the blank line at the
            // end (cli-core's `tail`); the live area is cleared after.
            text.push('\n');
            sb_cli_core::tail::note(sb_cli_core::tail::Stream::Stderr, text.as_bytes());
        }
        // indicatif's cursor-moving redraw doesn't clear rows below a
        // shorter area (draw_target.rs `draw_to_term`), so the area keeps
        // its tallest height; and it skips a wholly empty message
        // (style.rs), so a blank line is one space.
        self.tallest = self.tallest.max(live.len());
        let lines: Vec<&str> = (0..self.tallest)
            .map(|i| {
                live.get(i)
                    .map_or(" ", |l| if l.is_empty() { " " } else { l })
            })
            .collect();
        self.bar.set_message(lines.join("\n"));
    }

    /// Clear the live area. proto-runner's measured clear: the cursor-moving
    /// redraw off, so the clear is one erase per line and nothing is left.
    fn clear(&self) {
        self.multi.set_move_cursor(false);
        self.bar.finish_and_clear();
    }
}

/// Live (the tree redrawn in place) or plain (start and end lines), or
/// a live block drawn in place of the tree (`Runner::start_block`).
enum Mode {
    Live(Area),
    Plain,
    Block(BlockArea),
}

struct State {
    /// Set by the restore hook on a second Ctrl-C: no more drawing.
    stop: Arc<AtomicBool>,
    title: Title,
    /// Plain lines held for the run's end once a transient step has
    /// started: all are printed when a step failed, else only those of
    /// the steps that aren't transient (`Labels::transient`).
    waiting: Vec<Waiting>,
    tree: Tree,
    mode: Mode,
    sink: Sink,
    size: Size,
    clock: Clock,
    frame: usize,
    ended: bool,
    /// Paused (`Runner::pause_over`, `Runner::pause_below`): nothing is
    /// drawn until the next step, or the run's end.
    paused: bool,
    /// A step event's redraw, at most once a frame.
    throttle: Throttle,
}

/// When a step event redraws the live area (`State::redraw_soon`): at once
/// when the area was last drawn a [`FRAME`] ago or more, else at the next
/// frame, so a burst of step events costs a render a frame, not one an
/// event. Each render lays out the whole tree, every line of every step so
/// far: on a terminal a warm `sb update` rendered it about 110 times in
/// 2.1 s, 70% of sb's own work, for 57 draws indicatif let through (perf
/// round 5, ops finding 1). A line shows up to a frame later; what is
/// printed, and its order, stay the same, and a transient step's end
/// first draws what waits, so a transient step shows running at least
/// once. Why not indicatif's own limit
/// (`ProgressDrawTarget::stderr_with_hz`,
/// <https://docs.rs/indicatif/0.18.6/indicatif/struct.ProgressDrawTarget.html#method.stderr_with_hz>):
/// it limits the write to the terminal, not sb's layout of the tree before
/// `set_message`, and a draw it drops is never drawn later.
#[derive(Debug)]
struct Throttle {
    /// Off for the in-memory screen, whose tests draw every event.
    on: bool,
    /// When the live area was last rendered (tokio's clock, which the
    /// frames keep).
    drawn: Option<tokio::time::Instant>,
    /// An event's redraw waits for the next frame.
    pending: bool,
    /// Renders of the live area, for the tests.
    #[cfg(test)]
    renders: usize,
}

/// A plain line held for the run's end (`State::waiting`).
struct Waiting {
    /// It is a transient step's, or a step's under one.
    in_transient: bool,
    line: String,
}

/// The run's title, held back until the first line that is printed, so a
/// run of transient steps that all succeed leaves nothing
/// (`Labels::transient`).
enum Title {
    /// Not out yet; live, it heads the live area meanwhile.
    Held(String),
    /// Live: a step that isn't held has started, or the run ended
    /// without a step, so it is printed at the next redraw.
    Due(String),
    /// Printed, or it never will be.
    Shown,
}

/// What the drawing target takes, read together wherever a line is
/// written.
#[derive(Clone, Copy)]
struct Sink {
    colour: bool,
    /// Whether a line's own colour codes (a child's) are kept: colour on,
    /// and the profile isn't `ascii` ([`keeps_codes`]).
    codes: bool,
    /// Whether the target is a terminal: shown sensitive text shows only
    /// there (anywhere else stderr is a log; decision 8).
    terminal: bool,
}

/// Where the runner's times come from: the system's clock, or, on the
/// in-memory screen of the snapshot tests, a clock that stands still at
/// the runner's start, so every time reads `0.0s` however loaded the
/// machine is (times show tenths, decision 13). The smallest injection
/// that serves: the tree's own tests pass their instants in. Why not
/// tokio's paused clock: it moves std's `Instant` not at all and its own
/// on whenever the runtime idles, so times beside real child processes
/// (exec's tests) would vary; indicatif takes no clock.
#[derive(Clone, Copy)]
enum Clock {
    System,
    #[cfg(any(test, feature = "testing"))]
    Frozen(Instant),
}

impl Clock {
    fn now(self) -> Instant {
        match self {
            Clock::System => Instant::now(),
            #[cfg(any(test, feature = "testing"))]
            Clock::Frozen(at) => at,
        }
    }
}

#[derive(Clone)]
enum Size {
    Stderr,
    #[cfg(any(test, feature = "testing"))]
    Fixed {
        rows: usize,
        width: usize,
    },
    /// A reflowing screen's size, read at each redraw as stderr's is.
    #[cfg(test)]
    Reflowing(crate::reflow::Screen),
}

impl Size {
    /// The screen's rows and width: the terminal's, else 24 x 80.
    fn get(&self) -> (usize, usize) {
        match self {
            Size::Stderr => console::Term::stderr()
                .size_checked()
                .map_or((24, 80), |(rows, cols)| {
                    (usize::from(rows), usize::from(cols))
                }),
            #[cfg(any(test, feature = "testing"))]
            Size::Fixed { rows, width } => (*rows, *width),
            #[cfg(test)]
            Size::Reflowing(screen) => (
                usize::from(indicatif::TermLike::height(screen)),
                usize::from(screen.width()),
            ),
        }
    }
}

impl State {
    /// `redraw` for a step event: in live mode, at the next frame when the
    /// area was drawn under a frame ago (`Throttle`). The clock is read in
    /// live mode only, so a plain run costs nothing more.
    fn redraw_soon(&mut self) {
        if self.throttle.on
            && matches!(self.mode, Mode::Live(_))
            && self.throttle.drawn.is_some_and(|at| at.elapsed() < FRAME)
        {
            self.throttle.pending = true;
            return;
        }
        self.redraw();
    }

    /// Print what can be printed and redraw the live area (live mode).
    fn redraw(&mut self) {
        // Nothing after the restore hook ran, nor after the run's end (a
        // late close; indicatif's finished bar ignores messages anyway, so
        // this is defence in depth there).
        if self.stop.load(Ordering::SeqCst) || self.ended || self.paused {
            return;
        }
        if let Mode::Block(block) = &mut self.mode {
            block.draw();
            return;
        }
        let Mode::Live(area) = &mut self.mode else {
            return;
        };
        if self.throttle.on {
            self.throttle.drawn = Some(tokio::time::Instant::now());
        }
        self.throttle.pending = false;
        #[cfg(test)]
        {
            self.throttle.renders += 1;
        }
        let (rows, width) = self.size.get();
        let d = Draw {
            theme: theme::current(),
            colour: self.sink.colour,
            width,
            // A title not yet printed takes the live area's first row.
            rows: rows.saturating_sub(usize::from(!matches!(self.title, Title::Shown))),
            frame: self.frame,
            now: self.clock.now(),
        };
        let (mut printed, mut live) = self.tree.frame(&d);
        match std::mem::replace(&mut self.title, Title::Shown) {
            Title::Held(title) if printed.is_empty() => {
                live.insert(0, title.clone());
                self.title = Title::Held(title);
            }
            Title::Held(title) | Title::Due(title) => printed.insert(0, title),
            Title::Shown => {}
        }
        area.draw(&printed, &live);
    }

    /// The held title goes out, before the first line printed: printed
    /// now when plain, at the next redraw when live. Plain, nothing is
    /// printed after the run's end, as no other plain line is.
    fn show_title(&mut self) {
        if let Title::Held(title) = &mut self.title {
            let title = std::mem::take(title);
            self.title = match self.mode {
                Mode::Plain => {
                    if !self.ended {
                        plain_line(&title);
                    }
                    Title::Shown
                }
                Mode::Live(_) | Mode::Block(_) => Title::Due(title),
            };
        }
    }

    /// A plain line (plain mode only; none after the run's end): printed
    /// now, after the title, or held for the run's end once a transient
    /// step has started (`waiting`). `in_transient`: it is a transient
    /// step's, or a step's under one.
    fn plain(&mut self, in_transient: bool, line: String) {
        if !matches!(self.mode, Mode::Plain) || self.ended {
            return;
        }
        if self.tree.holding() {
            self.waiting.push(Waiting { in_transient, line });
            return;
        }
        self.show_title();
        plain_line(&line);
    }

    /// End the run once: the last lines printed, the live area cleared.
    /// While a panic unwinds, indicatif draws nothing (`MultiState::draw`
    /// and `draw_to_term` return early when `std::thread::panicking()`),
    /// so the screen keeps its last frame and nothing more is drawn here.
    fn end(&mut self) {
        if self.ended {
            return;
        }
        self.tree.end();
        // A run without any step still shows its title; one whose steps
        // were all transient and done leaves nothing.
        if self.tree.is_empty() {
            self.show_title();
        }
        // The plain lines held back, as the tree keeps its steps: all of
        // them when a step failed. Plain lines go through anstream, so
        // they print while a panic unwinds too; a panic counts as a
        // failure, as live mode then keeps its last frame, every step on it.
        let failed = self.tree.failed() || std::thread::panicking();
        for Waiting { in_transient, line } in std::mem::take(&mut self.waiting) {
            if failed || !in_transient {
                self.show_title();
                plain_line(&line);
            }
        }
        if std::thread::panicking() {
            self.ended = true;
            return;
        }
        if matches!(self.mode, Mode::Block(_)) {
            self.end_block();
            self.ended = true;
            return;
        }
        // The last draw, then nothing more (see `redraw`).
        self.redraw();
        self.ended = true;
        // After the restore hook ran (`stop`), nothing more is drawn.
        if let Mode::Live(area) = &self.mode
            && !self.stop.load(Ordering::SeqCst)
        {
            area.clear();
        }
    }
}

impl State {
    /// A frame: the spinner moves and the live part is drawn again; a
    /// block's tick waits while the size changes (`BlockArea::tick`).
    fn tick(&mut self) {
        self.frame += 1;
        let drawing = self.drawing();
        match &mut self.mode {
            Mode::Block(block) => {
                if drawing {
                    block.tick();
                }
            }
            Mode::Live(_) => {
                if self.tree.has_running() || self.throttle.pending {
                    self.redraw();
                }
            }
            Mode::Plain => {}
        }
    }

    /// Whether the live part is drawn: not after the restore hook ran,
    /// the run's end, or while paused (as `redraw` checks).
    fn drawing(&self) -> bool {
        !(self.stop.load(Ordering::SeqCst) || self.ended || self.paused)
    }

    /// A block run's end (term-ui spec, "Live block"): interrupted by a
    /// signal, its last frame stays, and the tree isn't printed
    /// (cli-core's block says "interrupted"); else the block is cleared
    /// and what the tree prints at its end is printed: a failed run's
    /// whole tree, with its error and pointer, and nothing for transient
    /// steps that all succeeded. Nothing after the restore hook ran.
    fn end_block(&mut self) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let (rows, width) = self.size.get();
        let d = Draw {
            theme: theme::current(),
            colour: self.sink.colour,
            width,
            rows,
            frame: self.frame,
            now: self.clock.now(),
        };
        let Mode::Block(block) = &mut self.mode else {
            return;
        };
        if block.interrupted() {
            block.keep();
            return;
        }
        block.clear();
        let mut printed = self.tree.take_printable(&d);
        match std::mem::replace(&mut self.title, Title::Shown) {
            Title::Held(title) if printed.is_empty() => self.title = Title::Held(title),
            Title::Held(title) | Title::Due(title) => printed.insert(0, title),
            Title::Shown => {}
        }
        block.print(&printed);
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    // Drawing state is whole between calls, so a poisoned lock is usable.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One run of steps, drawn as one tree (the root line is the title).
/// Live on a terminal; plain when the target isn't one (piped, CI,
/// `TERM=dumb`). No verbose option: the run log has the detail
/// (decision 9).
#[must_use = "dropping the runner ends the run's drawing"]
pub struct Runner {
    shared: Shared,
    shutdown: Shutdown,
    frames: Option<tokio::task::JoinHandle<()>>,
    /// The terminal's modes and cursor, put back at the end.
    saved: Saved,
    /// Puts the terminal back on a second Ctrl-C; removed at the end.
    restore: Option<RestoreHook>,
    /// Counts this runner as live until it is dropped; `None` while
    /// paused, so a prompt or an attached child may run.
    live: Option<Live>,
    /// Where it draws: a new live area is made there after
    /// [`Runner::pause_below`].
    target: Target,
    /// How it is paused, until the next step or the run's end.
    paused: Option<Pause>,
}

/// How a runner is paused (term-ui decision 14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pause {
    /// Under the alternate screen: the live area stays as drawn.
    Over,
    /// Under lines written on the normal screen: the live area is
    /// cleared, and drawn again below them.
    Below,
}

/// How many runners are live in the process, from start to drop: an
/// attached child takes sb's terminal, so exec refuses to start one while
/// a runner is live (exec spec, "Attached children"). std's atomic: no
/// dependency has an "a progress UI holds the terminal" flag.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// Whether a [`Runner`] is live in this process (started, not yet
/// finished or dropped).
pub fn runner_live() -> bool {
    LIVE.load(Ordering::SeqCst) > 0
}

/// One live runner, counted from start to drop.
struct Live;

impl Live {
    fn new() -> Self {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Live
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runner {
    /// Start drawing. Called inside the command's tokio runtime; the frame
    /// task runs on it. Never returns an error. `log` gives the failure
    /// block's pointer (Task 7).
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime when it draws live (`tokio::spawn` starts
    /// the frame task); plain drawing spawns nothing.
    pub fn start(
        title: &str,
        shutdown: &Shutdown,
        log: Option<&RunLog>,
        options: Options,
    ) -> Runner {
        Self::begin(title, shutdown, log, options, None)
    }

    /// Start a run whose live part is `block`'s text instead of the tree
    /// (term-ui spec, "Live block"; decision 15), as [`Runner::start`]
    /// otherwise: the same steps, run log, cancellation and endings. On a
    /// terminal the block is drawn in place at each frame; plain, it is
    /// never rendered. At its end the block is cleared, or, interrupted,
    /// kept; a failed run prints its tree as any run does. With
    /// [`Target::InMemory`], a block without a test screen is left out
    /// and the tree drawn.
    ///
    /// # Panics
    ///
    /// As [`Runner::start`].
    pub fn start_block(
        title: &str,
        shutdown: &Shutdown,
        log: Option<&RunLog>,
        options: Options,
        block: Block,
    ) -> Runner {
        Self::begin(title, shutdown, log, options, Some(block))
    }

    fn begin(
        title: &str,
        shutdown: &Shutdown,
        log: Option<&RunLog>,
        options: Options,
        block: Option<Block>,
    ) -> Runner {
        let pointer = log.map(RunLog::pointer);
        // The title is held back until the first line printed
        // (`State::title`). Live, it heads the live area meanwhile, so the
        // bar has drawn before the title is printed above it: a
        // `MultiProgress::println` before its bar first drew was lost
        // (seen on indicatif's in-memory terminal).
        let Options { target } = options;
        let kept = target.clone();
        let (mode, colour, size, clock, terminal, throttle) = match target {
            // A block on its test screen: always live, its clock still,
            // whatever the target.
            #[cfg(any(test, feature = "testing"))]
            _ if block.as_ref().is_some_and(|b| b.screen().is_some()) => {
                let block = block.expect("checked");
                let screen = block.screen().expect("checked").clone();
                let (rows, cols) = screen.size();
                let size = Size::Fixed {
                    rows: usize::from(rows),
                    width: usize::from(cols),
                };
                let colour = screen.colour();
                let clock = Clock::Frozen(Instant::now());
                let mode = Mode::Block(BlockArea::new(block, shutdown, colour));
                // The throttle is the tree's; a block draws every frame.
                (mode, colour, size, clock, true, false)
            }
            Target::Stderr => {
                // indicatif hides its stderr target when stderr isn't a
                // terminal or `TERM` is dumb or unset (draw_target.rs,
                // `ProgressDrawTarget::stderr`), so live follows it: a
                // hidden target would swallow every line.
                let target = ProgressDrawTarget::stderr();
                // The live target (`draw_target`, a `TermLike` one) has
                // no such check of its own, so this one stays.
                let colour = crate::colour_on(crate::Stream::Stderr);
                let mode = if target.is_hidden() {
                    Mode::Plain
                } else if let Some(block) = block {
                    Mode::Block(BlockArea::new(block, shutdown, colour))
                } else {
                    Mode::Live(Area::new(draw_target(&Target::Stderr)))
                };
                let terminal = console::Term::stderr().is_term();
                (mode, colour, Size::Stderr, Clock::System, terminal, true)
            }
            // Always live: the in-memory screen is for the live snapshots.
            #[cfg(any(test, feature = "testing"))]
            Target::InMemory { term, colour } => {
                let size = Size::Fixed {
                    rows: usize::from(indicatif::TermLike::height(&term)),
                    width: usize::from(indicatif::TermLike::width(&term)),
                };
                // No refresh limit, so every redraw reaches the screen:
                // `term_like` sets none
                // (<https://docs.rs/indicatif/0.18.6/indicatif/struct.ProgressDrawTarget.html#method.term_like>).
                // Why not `term_like_with_hz(.., u8::MAX)`: it still limits,
                // to a burst of 20 and then one draw every 3 ms by its own
                // `Instant::now()` (`RateLimiter`,
                // <https://docs.rs/crate/indicatif/0.18.6/source/src/draw_target.rs>),
                // which neither `Clock::Frozen` nor tokio's paused clock
                // (`start_paused`) moves: a test whose frames came with no
                // real time between them lost its last ones in a release
                // build, and nothing draws a dropped frame again.
                let target = draw_target(&Target::InMemory { term, colour });
                let clock = Clock::Frozen(Instant::now());
                (
                    Mode::Live(Area::new(target)),
                    colour,
                    size,
                    clock,
                    true,
                    false,
                )
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(State {
            stop: Arc::clone(&stop),
            title: Title::Held(title.to_string()),
            waiting: Vec::new(),
            tree: {
                let mut tree = Tree::default();
                tree.set_pointer(pointer);
                tree
            },
            mode,
            sink: Sink {
                colour,
                codes: keeps_codes(colour, theme::current().profile()),
                terminal,
            },
            size,
            clock,
            frame: 0,
            ended: false,
            paused: false,
            throttle: Throttle {
                on: throttle,
                drawn: None,
                pending: false,
                #[cfg(test)]
                renders: 0,
            },
        }));
        lock(&shared).redraw();
        let mut runner = Runner {
            shared,
            shutdown: shutdown.clone(),
            frames: None,
            saved: Saved::default(),
            restore: None,
            live: Some(Live::new()),
            target: kept,
            paused: None,
        };
        runner.draw_live();
        runner
    }

    /// Live: quiet the terminal (stderr's: the echoes off, the cursor
    /// hidden) before the first frame, hook its restore to a second
    /// Ctrl-C, and start the frames. At the start and after a pause.
    fn draw_live(&mut self) {
        let (live, on_stderr, pace, stop) = {
            let state = lock(&self.shared);
            // A block draws on stderr only from a stderr target.
            let (on_stderr, pace) = match &state.mode {
                Mode::Block(block) => (block.on_stderr(), BLOCK_FRAME),
                Mode::Live(_) | Mode::Plain => (matches!(self.target, Target::Stderr), FRAME),
            };
            (
                !matches!(state.mode, Mode::Plain),
                on_stderr,
                pace,
                Arc::clone(&state.stop),
            )
        };
        if !live {
            return;
        }
        if on_stderr {
            self.saved = Saved::quiet();
        }
        // cli-core puts the terminal back on a second Ctrl-C: drawing stops
        // first (no redraw starts once `stop` is set, and one under way is
        // waited for, briefly, well inside cli-core's 500 ms deadline).
        self.restore = self.saved.changed().then(|| {
            let (saved, stop, shared) = (
                self.saved.clone(),
                Arc::clone(&stop),
                Arc::clone(&self.shared),
            );
            self.shutdown.on_forced_exit(move || {
                stop.store(true, Ordering::SeqCst);
                for _ in 0..20 {
                    // Free, or poisoned (no draw under way either).
                    if !matches!(shared.try_lock(), Err(TryLockError::WouldBlock)) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                saved.clone().restore_for_exit();
            })
        });
        self.frames = Some(tokio::spawn(frames(Arc::clone(&self.shared), stop, pace)));
    }

    /// Pause for something on the alternate screen (a question asked
    /// with [`crate::confirm_over`], a full-screen view): the live area
    /// stays as drawn under it, the frames stop, the terminal's modes
    /// are put back and the runner stops counting as live (the prompts
    /// and exec's `attached` refuse while one is). The next
    /// [`Runner::step`] draws on in place. Nothing is printed (term-ui
    /// decision 14).
    pub fn pause_over(&mut self) {
        self.pause(Pause::Over);
    }

    /// Pause for lines on the normal screen (an attached child's, and
    /// the command's own around it): as [`Runner::pause_over`], and the
    /// live area is cleared; the next step, or the run's end, draws it
    /// again below them. Nothing is printed (term-ui decision 14).
    pub fn pause_below(&mut self) {
        self.pause(Pause::Below);
    }

    /// Why not indicatif's `MultiProgress::suspend`
    /// (<https://docs.rs/indicatif/0.18.6/indicatif/struct.MultiProgress.html#method.suspend>):
    /// it takes a synchronous closure and holds the area's lock for all of
    /// it ("avoid long-running operations"), where a pause spans awaited
    /// work (the migrations' playbooks, the viewer, a prompt). Why not
    /// `set_draw_target` to a hidden target: the line count of the
    /// in-place redraw lives in the target, so swapping it loses where the
    /// area is. A pause below makes a new area instead (`resume`).
    fn pause(&mut self, how: Pause) {
        if let Some(frames) = self.frames.take() {
            frames.abort();
        }
        {
            let mut state = lock(&self.shared);
            // Cleared once, however often it is paused below; drawn just
            // before, as the run's end clears it (`State::end`).
            let clears = how == Pause::Below && self.paused != Some(Pause::Below);
            // An event's redraw that waited for a frame is drawn before the
            // pause too, so nothing printed during it comes before the
            // event's lines.
            if clears || state.throttle.pending {
                state.redraw();
            }
            if clears && let Mode::Live(area) = &state.mode {
                area.clear();
            }
            if how == Pause::Below
                && self.paused != Some(Pause::Below)
                && let Mode::Block(block) = &mut state.mode
            {
                block.clear();
            }
            state.paused = true;
        }
        self.saved.restore();
        self.restore = None;
        self.live = None;
        if self.paused != Some(Pause::Below) {
            self.paused = Some(how);
        }
    }

    /// After a pause: a new live area when it was cleared, then drawing
    /// as at the start. `frames`: whether to draw on (a step), or only to
    /// end (the run's end).
    fn resume(&mut self, frames: bool) {
        let Some(how) = self.paused.take() else {
            return;
        };
        {
            let mut state = lock(&self.shared);
            if how == Pause::Below && matches!(state.mode, Mode::Live(_)) {
                state.mode = Mode::Live(Area::new(draw_target(&self.target)));
            }
            state.paused = false;
            // Drawn at once, a new area too: indicatif lost a `println`
            // before its bar first drew (see `Runner::start`).
            state.redraw();
        }
        if frames {
            self.live = Some(Live::new());
            self.draw_live();
        }
    }

    /// An info notice (`›`, muted) under the run's newest top-level
    /// step, finished or not: what the command decided between steps (a
    /// question's answer), kept in the tree and logged as a step's own
    /// notices are (term-ui decision 14).
    pub fn info(&mut self, text: impl Into<Line>) {
        self.notice(false, &text.into());
    }

    /// A warning notice (orange `!`) under the run's newest top-level
    /// step, as [`Runner::info`].
    pub fn warn(&mut self, text: impl Into<Line>) {
        self.notice(true, &text.into());
    }

    fn notice(&mut self, warn: bool, line: &Line) {
        let newest = lock(&self.shared).tree.last_top();
        let Some(id) = newest else {
            // No step to hang it under: the run log still has it.
            tracing::info!(warn, text = ?line.masked(), "notice before any step");
            return;
        };
        notice(&self.shared, id, None, warn, line, false);
    }

    /// Run one top-level step to its end, after the previous one. The
    /// body's result decides the ending ("Step endings" in the spec).
    ///
    /// # Errors
    ///
    /// The [`Exit`] the run ends with when the step doesn't finish: 1 when
    /// it failed, was interrupted or was stopped, or a quiet exit's own
    /// code passed up from its body.
    pub async fn step<T>(
        &mut self,
        labels: Labels,
        body: impl AsyncFnOnce(&mut Step) -> anyhow::Result<T>,
    ) -> Result<T, Exit> {
        self.resume(true);
        let context = Context {
            shared: Arc::clone(&self.shared),
            shutdown: self.shutdown.clone(),
        };
        let token = self.shutdown.token();
        run_step(&context, None, labels, &token, None, body).await
    }

    /// End the run at its happy end: print what is still live and clear
    /// the live area. Dropping the runner does the same.
    pub fn finish(mut self) {
        self.stop();
    }

    /// Hide the live part, run `f` (which writes on stdout: a section of
    /// a command's report) and draw the live part again: a block's in one
    /// synchronized update (term-ui spec, "Live block"), the tree's with
    /// indicatif's `MultiProgress::suspend`
    /// (<https://docs.rs/indicatif/0.18.6/indicatif/struct.MultiProgress.html#method.suspend>).
    /// Plain, paused or ended, `f` alone (paused over the alternate
    /// screen, what `f` writes lands there). Between steps: the state's
    /// lock is held while `f` runs.
    pub fn suspend<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let mut state = lock(&self.shared);
        let drawing = state.drawing();
        match &mut state.mode {
            Mode::Block(block) if drawing => block.suspend(f),
            Mode::Live(area) if drawing => area.multi.suspend(f),
            Mode::Block(_) | Mode::Live(_) | Mode::Plain => f(),
        }
    }

    fn stop(&mut self) {
        // The frame task first, so no frame lands after the last lines.
        if let Some(frames) = self.frames.take() {
            frames.abort();
        }
        // A paused run ends where it is: after a pause below, its tree is
        // drawn below what was written.
        self.resume(false);
        lock(&self.shared).end();
        // Then the terminal, every ending; the hook goes with it, so a
        // later second Ctrl-C can't restore stale modes.
        self.saved.restore();
        self.restore = None;
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What every step needs: the drawing state and the run's shutdown.
#[derive(Clone)]
struct Context {
    shared: Shared,
    shutdown: Shutdown,
}

/// Start step `labels` under `parent` (none: at the top), unless `token`
/// is already cancelled (then it isn't drawn and its body doesn't run).
/// Inside a concurrent sibling, `prefix` (its label) goes in front of the
/// plain start line.
fn begin(
    context: &Context,
    parent: Option<usize>,
    labels: &Labels,
    token: &CancellationToken,
    prefix: Option<&str>,
) -> Option<(usize, Instant)> {
    if token.is_cancelled() {
        tracing::info!(step = labels.running.as_str(), "step skipped (cancelled)");
        return None;
    }
    let mut state = lock(&context.shared);
    let started = state.clock.now();
    let id = state.tree.add(parent, labels.clone(), started);
    tracing::info!(step = labels.running.as_str(), "step started");
    // The title heads the live area until the tree is printed with it at
    // the run's end (decision 14); plain, the first line prints it.
    let held = state.tree.held(id);
    state.plain(held, prefixed(prefix, &format!("- {}", labels.running)));
    state.redraw_soon();
    Some((id, started))
}

/// A notice under step `id`, logged (secret values replaced), drawn in
/// the tree and, plain, printed; `prefix` is a concurrent sibling's
/// label. `running`: only while the step runs (a step's own notices: one
/// kept past its end draws nothing more); else under a finished step
/// too ([`Runner::info`]).
fn notice(
    shared: &Shared,
    id: usize,
    prefix: Option<&str>,
    warn: bool,
    line: &Line,
    running: bool,
) {
    let (
        Sink {
            colour,
            codes,
            terminal,
        },
        step,
    ) = {
        let state = lock(shared);
        (state.sink, state.tree.running_label(id).to_owned())
    };
    // Logged outside the lock: the log write blocks on the file.
    let step = step.as_str();
    // The log gets secret values replaced in place, always.
    for text in DisplayText::from_bytes(line.masked().as_bytes(), false).lines() {
        if warn {
            tracing::warn!(step, text = ?text, "notice");
        } else {
            tracing::info!(step, text = ?text, "notice");
        }
    }
    let mut state = lock(shared);
    if running && !state.tree.is_running(id) {
        return;
    }
    let held = state.tree.held(id);
    for text in line.on_screen(codes, terminal) {
        if matches!(state.mode, Mode::Plain) {
            let (role, mark) = if warn {
                (Role::Warn, "!")
            } else {
                (Role::Muted, "›")
            };
            let mark = paint(theme::current(), role, colour, mark);
            let line = prefixed(prefix, &format!("{mark} {text}"));
            state.plain(held, line);
        }
        state.tree.notice(id, warn, text);
    }
    state.redraw_soon();
}

/// `text` with a concurrent sibling's label in front, for plain mode.
fn prefixed(prefix: Option<&str>, text: &str) -> String {
    match prefix {
        Some(label) => format!("{label}: {text}"),
        None => text.to_string(),
    }
}

/// How a step's body ended, written once: `stopped_by` is the step's (or
/// its group's) token, cancelled when a sibling failed (the shutdown's own
/// cancels are told apart first).
fn conclude<T>(
    context: &Context,
    mut guard: Ending,
    result: anyhow::Result<T>,
    stopped_by: Option<&CancellationToken>,
) -> Result<T, Exit> {
    match result {
        Ok(value) => {
            guard.close(Status::Done, None);
            Ok(value)
        }
        Err(err) => Err(conclude_err(context, guard, &err, stopped_by)),
    }
}

/// Non-generic error path of [`conclude`]: kept out of line so every
/// `step.step`/`runner.step`/`group.spawn` return type shares one copy
/// of the failure formatting and logging code (ADR-026).
#[inline(never)]
fn conclude_err(
    context: &Context,
    mut guard: Ending,
    err: &anyhow::Error,
    stopped_by: Option<&CancellationToken>,
) -> Exit {
    let sibling_failed = stopped_by.is_some_and(CancellationToken::is_cancelled);
    let (status, exit) = ending(&context.shutdown, err, sibling_failed);
    // The error is logged with every ending (the spec's endings
    // table); only a failure shows it (a sensitive part withheld,
    // decision 8).
    let chain = shown_chain(err.as_ref());
    // A failed child (exec's `Failed`) anywhere in the chain gives
    // the times column its reason and adds its last lines.
    let child = err.chain().find_map(|e| e.downcast_ref::<ChildFailure>());
    let screen = if status == Status::Failed {
        let codes = lock(&context.shared).sink.codes;
        failure_lines(
            &chain,
            child.map_or_default(ChildFailure::last_lines),
            codes,
        )
    } else {
        Vec::new()
    };
    let failure = Failure {
        screen,
        record: chain.join(": "),
        // Cleaned as every drawn line is (it is public text).
        reason: child
            .filter(|_| status == Status::Failed)
            .map(|child| one_line(child.reason())),
    };
    guard.close(status, Some(failure));
    exit
}

/// Run a step under `parent` to its end (a top-level step, or a sub-step
/// one after another): the body borrows its `Step`. `prefix` is a
/// concurrent sibling's label, inherited by its sub-steps in plain mode.
async fn run_step<T>(
    context: &Context,
    parent: Option<usize>,
    labels: Labels,
    token: &CancellationToken,
    prefix: Option<String>,
    body: impl AsyncFnOnce(&mut Step) -> anyhow::Result<T>,
) -> Result<T, Exit> {
    let Some((id, started)) = begin(context, parent, &labels, token, prefix.as_deref()) else {
        return Err(Exit(1));
    };
    // Ends the step if this future is dropped before the body returns.
    let guard = Ending::new(context, id, labels, started, prefix.clone());
    let mut step = Step {
        context: context.clone(),
        id,
        name: guard.labels.running.clone(),
        token: token.child_token(),
        prefix,
    };
    let result = body(&mut step).await;
    // The step's own token: cancelled, past the shutdown's checks, only by
    // an ancestor group's stop, so a sub-step inside a stopped sibling
    // reads "stopped" too, at any depth.
    conclude(context, guard, result, Some(&step.token))
}

/// A step's error: its lines for the screen (a failure's only; cleaned),
/// and the chain as one string for the step's record (logged as is; the
/// tracing subscriber escapes control characters).
struct Failure {
    screen: Vec<String>,
    record: String,
    /// A failed child's reason for the times column (`exit 3`).
    reason: Option<String>,
}

/// A started step's ending, written once: by [`Ending::close`] when the
/// body returned, or on drop when the step's future was dropped first
/// ("stopped": `select!`, a timeout) or a panic unwound through it (✗).
struct Ending {
    shared: Shared,
    id: usize,
    labels: Labels,
    started: Instant,
    open: bool,
    /// A concurrent sibling's label, in front of the plain end line of a
    /// sub-step inside it.
    prefix: Option<String>,
}

impl Ending {
    fn new(
        context: &Context,
        id: usize,
        labels: Labels,
        started: Instant,
        prefix: Option<String>,
    ) -> Self {
        Ending {
            shared: Arc::clone(&context.shared),
            id,
            labels,
            started,
            open: true,
            prefix,
        }
    }

    /// Write the ending; `failure` is a failed or cancelled body's error
    /// (none for a panic, which shows only its own message). After the
    /// run's end (a late close), only the tree and the log hear of it.
    fn close(&mut self, status: Status, failure: Option<Failure>) {
        self.open = false;
        let now;
        {
            let mut state = lock(&self.shared);
            // A transient step's lines never stay on the screen: what
            // waits for a frame is drawn before one ends, so a transient
            // step shorter than a frame (a cache rebuild with little to
            // do) still shows running once, as every step did. Any other
            // step's finished line is printed, so it waits as events do.
            if state.throttle.pending && state.tree.held(self.id) && !std::thread::panicking() {
                state.redraw();
            }
            now = state.clock.now();
            let screen = failure.as_ref().map_or_default(|f| f.screen.clone());
            let reason = failure.as_ref().and_then(|f| f.reason.clone());
            state.tree.set_error(self.id, screen);
            state.tree.set_reason(self.id, reason.clone());
            state.tree.finish(self.id, status, now);
            // Plain lines go through anstream, so they still print while a
            // panic unwinds; the live area doesn't (see `State::end`).
            if matches!(state.mode, Mode::Plain) {
                let held = state.tree.held(self.id);
                let colour = state.sink.colour;
                let elapsed = now.duration_since(self.started);
                let line = end_line(
                    theme::current(),
                    &self.labels,
                    status,
                    reason.as_deref(),
                    elapsed,
                    colour,
                );
                state.plain(held, prefixed(self.prefix.as_deref(), &line));
                // The failure block, plainly: the error, then the pointer.
                if let (Status::Failed, Some(failure)) = (status, &failure) {
                    for line in &failure.screen {
                        state.plain(held, format!("  {line}"));
                    }
                    if let Some(pointer) = state.tree.pointer().map(str::to_owned) {
                        state.plain(held, format!("  details: {pointer}"));
                    }
                }
            }
            if !std::thread::panicking() {
                state.redraw_soon();
            }
        }
        // Logged outside the lock: the log write blocks on the file.
        // The same instant as the screen's time.
        let elapsed_ms =
            u64::try_from(now.duration_since(self.started).as_millis()).unwrap_or(u64::MAX);
        let step = self.labels.running.as_str();
        let outcome = outcome(status);
        match (status, failure) {
            (Status::Done, _) => tracing::info!(step, outcome, elapsed_ms, "step finished"),
            // The step's own record carries its error and causes, since the
            // run record then only says `exit 1`; the sensitive part is
            // already withheld (`shown_chain`).
            (_, Some(failure)) => {
                let error = failure.record;
                tracing::warn!(step, outcome, elapsed_ms, error, "step finished");
            }
            (_, None) => tracing::warn!(step, outcome, elapsed_ms, "step finished"),
        }
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        if self.open {
            let status = if std::thread::panicking() {
                Status::Failed
            } else {
                Status::Stopped
            };
            self.close(status, None);
        }
    }
}

/// How a failed body's step ends, and what comes back, in the spec's
/// order: interrupted, stopped by the command's own request, stopped by a
/// failing sibling, a quiet exit passed up, or failed. A signal and the
/// command's own request both cancel every step's token, so the shutdown
/// alone says which it was; a sibling's failure cancels only its group's.
fn ending(shutdown: &Shutdown, err: &anyhow::Error, sibling_failed: bool) -> (Status, Exit) {
    if shutdown.interrupted() {
        (Status::Interrupted, Exit(1))
    } else if shutdown.requested().is_some() || sibling_failed {
        (Status::Stopped, Exit(1))
    } else if let Some(code) = quiet_exit(err.as_ref()) {
        (Status::SubStepFailed, Exit(code))
    } else {
        (Status::Failed, Exit(1))
    }
}

/// A step's outcome in the run log.
fn outcome(status: Status) -> &'static str {
    match status {
        Status::Running => "running",
        Status::Done => "done",
        Status::Failed => "failed",
        Status::Interrupted => "interrupted",
        Status::Stopped => "stopped",
        Status::SubStepFailed => "sub-step failed",
    }
}

/// A running step. Sequential bodies borrow it (`&mut`), so it can't
/// outlive their step; a concurrent sibling owns its own, and if it keeps
/// it past its end (a detached task), later lines are logged only and
/// `step`/`group` return `Exit(1)` without drawing.
pub struct Step {
    context: Context,
    id: usize,
    /// The running label, naming the step in the run log.
    name: String,
    token: CancellationToken,
    /// A concurrent sibling's label, in front of its lines (and its
    /// sub-steps' lines) in plain mode.
    prefix: Option<String>,
}

impl Step {
    /// Whether the step is still running (read from the tree, under the
    /// drawing lock, so it can't race the step's ending).
    fn is_open(&self) -> bool {
        lock(&self.context.shared).tree.is_running(self.id)
    }

    /// Run a sub-step (a deeper branch) to its end; this step's subtree
    /// stays live until this step ends (decision 7). See the spec's "Step
    /// endings".
    ///
    /// # Errors
    ///
    /// The [`Exit`] the run ends with when the step doesn't finish: 1 when
    /// it failed, was interrupted or was stopped, or a quiet exit's own
    /// code passed up from its body.
    pub async fn step<T>(
        &mut self,
        labels: Labels,
        body: impl AsyncFnOnce(&mut Step) -> anyhow::Result<T>,
    ) -> Result<T, Exit> {
        if !self.is_open() {
            tracing::info!(
                step = labels.running.as_str(),
                "step skipped (its parent ended)"
            );
            return Err(Exit(1));
        }
        let context = self.context.clone();
        let token = self.token.clone();
        let prefix = self.prefix.clone();
        run_step(&context, Some(self.id), labels, &token, prefix, body).await
    }

    /// Concurrent sub-steps: [`Group::spawn`] each, then [`Group::join`].
    pub fn group<T: Send + 'static>(&mut self) -> Group<'_, T> {
        self.new_group(true)
    }

    /// Concurrent sub-steps that all run to their end (config decision
    /// 3): [`GroupAll::spawn`] each, then [`GroupAll::join`].
    pub fn group_all<T: Send + 'static>(&mut self) -> GroupAll<'_, T> {
        GroupAll(self.new_group(false))
    }

    fn new_group<T: Send + 'static>(&mut self, stop_on_failure: bool) -> Group<'_, T> {
        Group {
            token: self.token.child_token(),
            parent: self,
            stop_on_failure,
            tasks: JoinSet::new(),
            slots: Vec::new(),
            indexes: HashMap::new(),
        }
    }

    /// The token this step watches: a child of `shutdown.token()`,
    /// cancelled by Ctrl-C, by the command's own `Shutdown::request`, or by
    /// a failing concurrent sibling (decision 7). A body stops early when
    /// it is cancelled and returns its error.
    #[must_use]
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// An info notice (`›`, muted) under this step, kept in the tree.
    pub fn info(&mut self, text: impl Into<Line>) {
        self.notice(false, &text.into());
    }

    /// A warning notice (orange `!`) under this step, kept in the tree.
    pub fn warn(&mut self, text: impl Into<Line>) {
        self.notice(true, &text.into());
    }

    fn notice(&mut self, warn: bool, line: &Line) {
        notice(
            &self.context.shared,
            self.id,
            self.prefix.as_deref(),
            warn,
            line,
            true,
        );
    }

    /// Output: shown in the live tail (or plainly) and logged (sensitive
    /// text: see [`Line`]). Text is
    /// made into lines by [`DisplayText`]: split at `\n`; a `\r` keeps
    /// what follows it (progress output); only colour codes are kept, and
    /// only on a coloured target under a colour profile (not `ascii`,
    /// [`keeps_codes`]); tabs become spaces; every other escape sequence,
    /// with its payload, and other control characters are dropped; a line
    /// wider than the screen is cut with `…` while live and wrapped inside
    /// the finished tree (term-ui spec, "Long lines"). The log gets each
    /// line as `DisplayText` with colour off, whole. The live area
    /// shows new lines on the next frame, so streamed output doesn't
    /// redraw the tree per line.
    pub fn output(&mut self, text: impl Into<Line>) {
        let line = text.into();
        let Sink {
            codes, terminal, ..
        } = lock(&self.context.shared).sink;
        // Logged outside the lock (the log write blocks on the file), as
        // plain text whatever the screen gets, and whole; secret values
        // replaced in place, always.
        let step = self.name.as_str();
        for text in DisplayText::from_bytes(line.masked().as_bytes(), false).lines() {
            tracing::info!(step, text = ?text, "output");
        }
        let mut state = lock(&self.context.shared);
        // A step kept past its end draws nothing more.
        if !state.tree.is_running(self.id) {
            return;
        }
        let held = state.tree.held(self.id);
        for text in line.on_screen(codes, terminal) {
            state.plain(held, prefixed(self.prefix.as_deref(), &text));
            state.tree.output(self.id, text);
        }
    }
}

/// Whether a line's own colour codes (a child's output) are kept: only
/// with colour on and a colour profile; `ascii` means no SGR code in
/// anything term-ui draws. What callers pass [`DisplayText::from_bytes`]
/// as `colour`.
#[must_use]
pub fn keeps_codes(colour: bool, profile: theme::Profile) -> bool {
    colour && profile != theme::Profile::Ascii
}

/// Text as the lines [`DisplayText`] makes of it, ready to draw. A line
/// that leaves colour codes on gets anstyle's reset
/// (<https://docs.rs/anstyle/1.0.15/anstyle/struct.Reset.html>) at its
/// end: a child's colour left on would run into the tree's guide lines,
/// the next row and, at the end, the shell's prompt. What it left on
/// (`carry::Open`: the codes since its last reset, each attribute's
/// latest) opens the next line of the same text again, so a coloured
/// block shows on every line, as a terminal shows it. A line that ends
/// reset, or holds no code, is unchanged.
pub(crate) fn lines(text: &str, codes: bool) -> Vec<String> {
    lines_after(&mut Open::default(), text, codes)
}

/// [`lines`], opened with what the lines before them left on (`open`),
/// which is left as these lines leave it.
fn lines_after(open: &mut Open, text: &str, codes: bool) -> Vec<String> {
    let reset = anstyle::Reset.render().to_string();
    DisplayText::from_bytes(text.as_bytes(), codes)
        .lines()
        .map(|line| {
            let opened = if open.is_empty() {
                line.to_owned()
            } else {
                format!("{}{line}", open.render())
            };
            open.after(line);
            if open.is_empty() {
                opened
            } else {
                format!("{opened}{reset}")
            }
        })
        .collect()
}

/// A failure's lines on the screen: each error of the chain on its own,
/// then the child's last lines, each opened with what the ones before it
/// left on, as a child's lines in the step's output are (exec's
/// [`crate::Carry`]).
fn failure_lines(chain: &[String], child_lines: &[String], codes: bool) -> Vec<String> {
    let mut open = Open::default();
    chain
        .iter()
        .flat_map(|line| lines(line, codes))
        .chain(
            child_lines
                .iter()
                .flat_map(|line| lines_after(&mut open, line, codes)),
        )
        .collect()
}

/// A child's reason as one plain line: its lines run together, as
/// control characters (newline among them) were dropped before.
fn one_line(text: &str) -> String {
    DisplayText::from_bytes(text.as_bytes(), false)
        .lines()
        .collect()
}

/// Concurrent sibling steps under one parent, drawn in full in start
/// order (decision 7). Each runs as a tokio task (`JoinSet`,
/// <https://docs.rs/tokio/1.54.1/tokio/task/struct.JoinSet.html>), so bodies
/// own what they use and get their own `Step`; each runs in the run's span
/// (<https://docs.rs/tracing/0.1.44/tracing/trait.Instrument.html#method.in_current_span>).
/// The errgroup-style stop is a child `CancellationToken`
/// (<https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html>),
/// cancelled as soon as a sibling fails or panics ([`GroupAll`]: never by
/// its siblings). Borrows the parent, so it can't add lines or steps
/// meanwhile. Dropped without [`Group::join`], its open steps read
/// "stopped" at once (their tasks are
/// aborted too). Known limit: a sibling that panicked in a group dropped
/// without `join` reads "stopped", as tokio keeps the panic in the dropped
/// `JoinSet`.
#[must_use = "join the group; dropping it stops its steps"]
pub struct Group<'a, T> {
    parent: &'a mut Step,
    /// Cancelled when a sibling fails, in a stopping group (and by Ctrl-C
    /// or an ancestor's stop, through the parent's).
    token: CancellationToken,
    /// False for [`GroupAll`]: a failure or a panic cancels no sibling.
    stop_on_failure: bool,
    tasks: JoinSet<(usize, Result<T, Exit>)>,
    /// Each sibling's ending, until it is written: a task takes its own
    /// when its body returns; the group closes what is left when dropped,
    /// and a panicked sibling's when joined.
    slots: Vec<Slot>,
    /// Which sibling a task is, for a panic's `JoinError`.
    indexes: HashMap<tokio::task::Id, usize>,
}

type Slot = Arc<Mutex<Option<Ending>>>;

fn take(slot: &Slot) -> Option<Ending> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Cancels a group's token if a sibling's body panics, so the others stop
/// at once.
struct CancelOnPanic(CancellationToken);

impl Drop for CancelOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.cancel();
        }
    }
}

/// Stops the live tree's drawing for good if a sibling's body panics, in
/// any group (ui-M3): std's panic message is already on stderr by then,
/// and a redraw (the frames, the other siblings' lines) would move the
/// cursor up over it. The same flag as a forced exit's restore hook sets.
/// The panic itself reaches the run log through cli-core's panic hook.
/// Why a guard rather than a check in `redraw`: the sibling runs on a
/// runtime worker, and only its own thread knows it is panicking
/// (`std::thread::panicking`). Why not scopeguard's `guard_on_unwind`: the
/// same `thread::panicking` check, not worth a direct dependency.
struct StopDrawingOnPanic(Arc<AtomicBool>);

impl Drop for StopDrawingOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

impl<T: Send + 'static> Group<'_, T> {
    /// Start a sibling now (its place in the tree is its start order).
    pub fn spawn<F, Fut>(&mut self, labels: Labels, body: F)
    where
        F: FnOnce(Step) -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let index = self.slots.len();
        let context = self.parent.context.clone();
        let parent = self.parent.is_open().then_some(self.parent.id);
        let begun =
            parent.and_then(|parent| begin(&context, Some(parent), &labels, &self.token, None));
        // The ending exists from the start, so a sibling aborted before it
        // ever ran still ends.
        let ending = begun.map(|(id, started)| Ending::new(&context, id, labels, started, None));
        let step = ending.as_ref().map(|ending| Step {
            context: context.clone(),
            id: ending.id,
            name: ending.labels.running.clone(),
            token: self.token.child_token(),
            prefix: Some(ending.labels.running.clone()),
        });
        let slot: Slot = Arc::new(Mutex::new(ending));
        self.slots.push(Arc::clone(&slot));
        // The group's token: cancelled by an ancestor (its failure, Ctrl-C)
        // in either mode, so a body's error then reads "stopped"; only a
        // stopping group's failure cancels it too.
        let token = self.token.clone();
        let stop_on_failure = self.stop_on_failure;
        let stop_drawing = Arc::clone(&lock(&context.shared).stop);
        let handle = self.tasks.spawn(
            async move {
                let Some(step) = step else {
                    return (index, Err(Exit(1)));
                };
                // Dropped in reverse order: drawing stops before the cancel
                // wakes the siblings, whose endings would redraw.
                let _cancel_on_panic = stop_on_failure.then(|| CancelOnPanic(token.clone()));
                let _stop_drawing = StopDrawingOnPanic(stop_drawing);
                let result = body(step).await;
                // Already closed: the group was dropped meanwhile.
                let Some(guard) = take(&slot) else {
                    return (index, Err(Exit(1)));
                };
                let outcome = conclude(&context, guard, result, Some(&token));
                // A failure stops the others at once (after its own ending,
                // so it doesn't read itself as stopped).
                if outcome.is_err() && stop_on_failure {
                    token.cancel();
                }
                (index, outcome)
            }
            .in_current_span(),
        );
        self.indexes.insert(handle.id(), index);
    }

    /// Wait for every sibling; results in spawn order (`join_next` mapped
    /// back by index; why not `JoinSet::join_all`: it returns completion
    /// order and panics on any `JoinError`; why not tokio-util's
    /// `JoinQueue`: joining in spawn order would see a later sibling's
    /// failure only after earlier ones finish). The first failure's `Exit`
    /// comes back once all have returned, as errgroup waits too. A
    /// panicking sibling is marked failed and the others are waited for,
    /// then the panic resumes (tokio's `JoinError::into_panic` with
    /// `std::panic::resume_unwind`, as tokio's docs advise).
    ///
    /// # Errors
    ///
    /// The first failed sibling's [`Exit`] (see [`Step::step`]).
    pub async fn join(mut self) -> Result<Vec<T>, Exit> {
        let (results, first) = self.wait().await;
        match first {
            Some(exit) => Err(exit),
            None => Ok(results.into_iter().flatten().flatten().collect()),
        }
    }

    /// Wait for every task: each sibling's result by spawn index (`None`
    /// for a task the runtime cancelled), and the first failure seen. A
    /// failure cancels the others in a stopping group. A panic resumes
    /// once all have returned.
    async fn wait(&mut self) -> (Vec<Option<Result<T, Exit>>>, Option<Exit>) {
        let mut results: Vec<Option<Result<T, Exit>>> =
            (0..self.slots.len()).map(|_| None).collect();
        let mut first = None;
        let mut panic = None;
        while let Some(joined) = self.tasks.join_next().await {
            match joined {
                Ok((index, Ok(value))) => results[index] = Some(Ok(value)),
                Ok((index, Err(exit))) => {
                    if self.stop_on_failure {
                        self.token.cancel();
                    }
                    // `Exit` isn't `Clone`: the same code, kept twice.
                    first.get_or_insert(Exit(exit.0));
                    results[index] = Some(Err(exit));
                }
                Err(err) if err.is_panic() => {
                    if self.stop_on_failure {
                        self.token.cancel();
                    }
                    if let Some(mut ending) = self
                        .indexes
                        .get(&err.id())
                        .and_then(|&i| take(&self.slots[i]))
                    {
                        ending.close(Status::Failed, None);
                    }
                    panic.get_or_insert(err.into_panic());
                }
                // A cancelled task (the runtime shutting down): no result.
                Err(_) => {
                    first.get_or_insert(Exit(1));
                }
            }
        }
        if let Some(panic) = panic {
            std::panic::resume_unwind(panic);
        }
        (results, first)
    }
}

/// Concurrent sibling steps that all run to their end (config decision
/// 3): a [`Group`] whose failures and panics cancel no sibling. Ctrl-C,
/// the command's own request and dropping it without
/// [`GroupAll::join`] act as on a [`Group`].
#[must_use = "join the group; dropping it stops its steps"]
pub struct GroupAll<'a, T>(Group<'a, T>);

impl<T: Send + 'static> GroupAll<'_, T> {
    /// Start a sibling now (its place in the tree is its start order).
    pub fn spawn<F, Fut>(&mut self, labels: Labels, body: F)
    where
        F: FnOnce(Step) -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        self.0.spawn(labels, body);
    }

    /// Wait for every sibling; each one's result in spawn order (`Exit(1)`
    /// for one the runtime cancelled). A panicking sibling is marked
    /// failed and the others are waited for, then the panic resumes. The
    /// parent's body returning the first failure with `?` makes its step
    /// read "sub-step failed", as after [`Group::join`]. Joined in
    /// completion order, not with tokio-util's `JoinQueue` (spawn order):
    /// a panicked sibling's ending is written when it is joined, so it
    /// would read running until the earlier siblings finish.
    pub async fn join(mut self) -> Vec<Result<T, Exit>> {
        let (results, _) = self.0.wait().await;
        results
            .into_iter()
            .map(|result| result.unwrap_or(Err(Exit(1))))
            .collect()
    }
}

impl<T> Drop for Group<'_, T> {
    /// Close every sibling still open, at once ("stopped", or ✗ while a
    /// panic unwinds): their tasks are aborted with the `JoinSet`, but only
    /// on a later scheduler tick. The group's token is cancelled too, also
    /// after a successful `join`, so a `Step` kept past its end has a
    /// cancelled token.
    fn drop(&mut self) {
        self.token.cancel();
        // Each ending's own drop decides: "stopped", or ✗ while a panic
        // unwinds (the endings table's order).
        for slot in &self.slots {
            drop(take(slot));
        }
    }
}

/// A notice or output line: plain text, with secret values marked where
/// they sit (decision 8, amended): `Line::new("cloudflare.token: ")
/// .secret(token)`. A secret value shows as `[REDACTED]` in its place, on
/// screen and in the log; the rest of the line stays. From `&str`,
/// `String` and `&String`: all plain.
pub struct Line {
    parts: Vec<Part>,
    shown: bool,
}

/// A piece of a line: plain text, or a secret value.
struct Part {
    text: String,
    secret: bool,
}

impl Line {
    /// A line of plain text; add secret values with [`Line::secret`].
    pub fn new(text: impl Into<String>) -> Self {
        Line {
            parts: vec![Part {
                text: text.into(),
                secret: false,
            }],
            shown: false,
        }
    }

    /// A line that is a secret value as a whole (a credential printed on
    /// its own): `Line::new("").secret(value)`.
    pub fn sensitive(value: impl Into<String>) -> Self {
        Line::new("").secret(value)
    }

    /// Add a secret value at the end of the line.
    #[must_use]
    pub fn secret(mut self, value: impl Into<String>) -> Self {
        self.parts.push(Part {
            text: value.into(),
            secret: true,
        });
        self
    }

    /// Add plain text after a secret value.
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.parts.push(Part {
            text: text.into(),
            secret: false,
        });
        self
    }

    /// Show the secret values to the command's user (a command whose job is
    /// to show them, such as creating a token): on a terminal only, since
    /// stderr anywhere else (a file, the journal, CI) is a log. Still never
    /// logged. No effect on a line without secrets.
    #[must_use]
    pub fn shown(self) -> Self {
        Line {
            shown: true,
            ..self
        }
    }

    /// The line with its secret values replaced in place.
    fn masked(&self) -> String {
        self.parts
            .iter()
            .map(|part| {
                if part.secret {
                    WITHHELD
                } else {
                    part.text.as_str()
                }
            })
            .collect()
    }

    /// The line as written.
    fn revealed(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }

    /// The lines the screen gets.
    fn on_screen(&self, codes: bool, terminal: bool) -> Vec<String> {
        let text = if self.shown && terminal {
            self.revealed()
        } else {
            self.masked()
        };
        lines(&text, codes)
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Self {
        Line::new(text)
    }
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Line::new(text)
    }
}

impl From<&String> for Line {
    fn from(text: &String) -> Self {
        Line::new(text.clone())
    }
}

/// The live area's drawing target for `target`: stderr's, or the
/// in-memory screen's with no refresh limit (see [`Runner::start`]).
fn draw_target(target: &Target) -> ProgressDrawTarget {
    match target {
        // `ProgressDrawTarget::stderr`'s terminal and refresh limit
        // (<https://docs.rs/indicatif/0.18.6/indicatif/struct.ProgressDrawTarget.html#method.stderr>),
        // its rows ended by line ends ([`Rows`]).
        Target::Stderr => ProgressDrawTarget::term_like_with_hz(
            Box::new(Rows::new(console::Term::buffered_stderr())),
            20,
        ),
        #[cfg(any(test, feature = "testing"))]
        Target::InMemory { term, .. } => live_target(term.clone()),
    }
}

/// The tests' live area on `term`, each row ended by a line end
/// ([`Rows`]) as on stderr, with no refresh limit (see [`Runner::start`]).
#[cfg(any(test, feature = "testing"))]
fn live_target(term: impl indicatif::TermLike + 'static) -> ProgressDrawTarget {
    ProgressDrawTarget::term_like(Box::new(Rows::new(term)))
}

/// Move the spinner every [`FRAME`], skipping missed ticks
/// (<https://docs.rs/tokio/1.54.1/tokio/time/enum.MissedTickBehavior.html>).
/// `stop` is set by the restore hook on a second Ctrl-C, before it puts the
/// terminal back; the frame task then ends (and `State::redraw` draws
/// nothing more either).
async fn frames(shared: Shared, stop: Arc<AtomicBool>, pace: Duration) {
    let mut tick = tokio::time::interval(pace);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let mut state = lock(&shared);
        if state.ended {
            return;
        }
        state.tick();
    }
}

/// A plain-mode line on stderr (sb-go's plain mode when not interactive;
/// its verbose half is dropped, decision 9).
fn plain_line(line: &str) {
    // anstream strips the codes when stderr's choice is no colour;
    // recorded for the blank line at the end (cli-core's `tail`).
    let _ = write_line(
        &mut sb_cli_core::tail::Tracked::stderr(anstream::stderr()),
        line,
    );
}

/// `line` and its break to `out` in one write, where `writeln!` on
/// unbuffered stderr made two (anstream, when it strips codes, writes
/// each run of text between them apart; a plain line has none when
/// colour is off). A line that fits is joined on the stack: a new string
/// for each line cost more instructions than `writeln!`'s two writes
/// (performance round 5: 0.7% more on 100,000 streamed lines).
fn write_line(out: &mut impl Write, line: &str) -> std::io::Result<()> {
    let mut joined = [0_u8; 256];
    match joined.get_mut(..=line.len()) {
        Some(joined) => {
            let (text, end) = joined.split_at_mut(line.len());
            text.copy_from_slice(line.as_bytes());
            end[0] = b'\n';
            out.write_all(joined)
        }
        None => out.write_all([line, "\n"].concat().as_bytes()),
    }
}

/// A plain-mode end line: `✓ <done label>   2.0s`, or ✗ with the label and
/// why (`interrupted · 2.0s`); the time three spaces after the label, as in
/// the live tree (decision 11), in the tree's form (decision 13).
fn end_line(
    theme: &theme::Theme,
    labels: &Labels,
    status: Status,
    reason: Option<&str>,
    elapsed: Duration,
    colour: bool,
) -> String {
    let shown = crate::tree::time(elapsed);
    let gap = " ".repeat(crate::tree::GAP);
    let (role, text) = match status {
        // A step is never still running when its end line is written.
        Status::Running | Status::Done => (Role::Ok, format!("✓ {}{gap}{shown}", labels.done)),
        Status::Failed => (
            Role::Problem,
            format!(
                "✗ {}{gap}{}",
                labels.failure.as_deref().unwrap_or(&labels.running),
                crate::tree::failed_time(reason, elapsed)
            ),
        ),
        Status::Interrupted => (
            Role::Warn,
            format!("✗ {}{gap}interrupted · {shown}", labels.running),
        ),
        Status::Stopped => (
            Role::Warn,
            format!("✗ {}{gap}stopped · {shown}", labels.running),
        ),
        Status::SubStepFailed => (
            Role::Warn,
            format!("✗ {}{gap}sub-step failed · {shown}", labels.running),
        ),
    };
    paint(theme, role, colour, &text)
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Step")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl<T> std::fmt::Debug for Group<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Group")
            .field("parent", &self.parent)
            .field("running", &self.tasks.len())
            .finish_non_exhaustive()
    }
}

impl<T> std::fmt::Debug for GroupAll<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("GroupAll").field(&self.0).finish()
    }
}

/// The masked text (a secret as [`WITHHELD`]), as the log has it.
impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("text", &self.masked())
            .field("shown", &self.shown)
            // The parts are in `text`, masked.
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
