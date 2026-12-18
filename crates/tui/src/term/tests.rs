use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState};
use rustix::process::Rlimit;

fn limit(current: Option<u64>, maximum: Option<u64>) -> Rlimit {
    Rlimit { current, maximum }
}

/// Up to min(hard, 262144), never down; an unlimited hard limit is
/// the 262144.
#[test]
fn the_open_files_limit_rises_as_journalctls() {
    assert_eq!(
        raised_open_files(&limit(Some(1024), Some(1 << 20))),
        Some(262_144)
    );
    assert_eq!(raised_open_files(&limit(Some(1024), None)), Some(262_144));
    assert_eq!(
        raised_open_files(&limit(Some(1024), Some(4096))),
        Some(4096)
    );
    assert_eq!(
        raised_open_files(&limit(Some(4095), Some(4096))),
        Some(4096)
    );
    assert_eq!(raised_open_files(&limit(Some(4096), Some(4096))), None);
    assert_eq!(raised_open_files(&limit(Some(262_144), None)), None);
    assert_eq!(
        raised_open_files(&limit(Some(1 << 20), Some(1 << 20))),
        None
    );
    assert_eq!(raised_open_files(&limit(None, None)), None);
}
use futures_util::stream;
use ratatui::backend::TestBackend;
use ratatui::widgets::Paragraph;

/// Counts what the loop asks of it, and when; answers keys from a
/// script: `q` quits, `r` and any paste ask for a frame, anything else
/// doesn't.
#[derive(Default)]
struct Script {
    inputs: Vec<Input>,
    /// When each tick came.
    ticks: Vec<Instant>,
    draws: usize,
    /// When each frame was drawn, from the loop's start.
    drawn: Vec<Duration>,
    started: Option<Instant>,
    tick_flow: Option<Flow>,
    /// When the next tick is asked for; each tick asks for the next
    /// one `tick_again` later, or for none.
    tick_at: Option<Instant>,
    tick_again: Option<Duration>,
    /// The inputs seen when each wake came.
    wakes: Vec<usize>,
    wake_flow: Option<Flow>,
    first_frame_waits: bool,
    /// The last key was `p`: it asked its source for a page.
    asked_page: bool,
    /// The wake, counted from 1, that brings the page `p` asked for.
    page_at_wake: Option<usize>,
}

impl App for Script {
    fn input(&mut self, input: Input) -> Flow {
        self.asked_page = matches!(&input, Input::Key(key) if key.code == KeyCode::Char('p'));
        let flow = match &input {
            Input::Key(key) if key.code == KeyCode::Char('q') => Flow::Quit,
            Input::Key(key) if matches!(key.code, KeyCode::Char('r' | 'p')) => Flow::Redraw,
            Input::Paste(_) => Flow::Redraw,
            _ => Flow::Unchanged,
        };
        self.inputs.push(input);
        flow
    }

    fn tick_at(&self) -> Option<Instant> {
        self.tick_at
    }

    fn first_frame_waits(&self) -> bool {
        self.first_frame_waits
    }

    fn key_frame_waits(&self) -> bool {
        self.asked_page
    }

    fn tick(&mut self) -> Flow {
        let now = Instant::now();
        self.ticks.push(now);
        self.tick_at = self.tick_again.map(|again| now + again);
        self.tick_flow.unwrap_or(Flow::Unchanged)
    }

    fn wake(&mut self) -> Flow {
        self.wakes.push(self.inputs.len());
        if self.page_at_wake == Some(self.wakes.len()) {
            self.asked_page = false;
        }
        self.wake_flow.unwrap_or(Flow::Unchanged)
    }

    fn draw(&mut self, frame: &mut Frame<'_>) {
        self.draws += 1;
        let started = *self.started.get_or_insert_with(Instant::now);
        self.drawn.push(started.elapsed());
        frame.render_widget(Paragraph::new(format!("draw {}", self.draws)), frame.area());
    }
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> Input {
    Input::Key(KeyEvent::new(code, modifiers))
}

fn char_key(c: char) -> Input {
    key(KeyCode::Char(c), KeyModifiers::NONE)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// How long, in the tests' paused time, a loop may run before the test
/// fails: past every script's last event (a minute at most). Paused
/// time jumps ahead whenever the runtime has nothing to do, so a loop
/// left waiting fails here at once, and one drawing or ticking forever
/// within seconds, instead of hanging the test run
/// (tokio 1.54.1, `time::pause`'s auto-advance:
/// <https://docs.rs/tokio/1.54.1/tokio/time/fn.pause.html>).
const LOOP_BOUND: Duration = Duration::from_secs(3600);

/// The same in real time, for the tests that run the loop without
/// pausing time: far past their few milliseconds.
const REAL_LOOP_BOUND: Duration = Duration::from_secs(20);

/// Await `run`, failing the test with `what` if it still runs at
/// `bound`.
async fn ended<T>(bound: Duration, what: &str, run: impl Future<Output = T>) -> T {
    tokio::time::timeout(bound, run)
        .await
        .unwrap_or_else(|_| panic!("{what} still ran after {bound:?}"))
}

/// Run the loop on a 20×2 test terminal, each of `events` sent at its
/// time from the start (then the channel stays open, so the loop
/// waits), with `wake` as the sources' wake; a loop still running at
/// [`LOOP_BOUND`] fails the test.
async fn run_with(
    app: &mut Script,
    events: Vec<(Duration, Event)>,
    token: &CancellationToken,
    wake: &Notify,
) -> io::Result<Ending> {
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).expect("test terminal");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let start = Instant::now();
    let feed = async {
        for (at, event) in events {
            tokio::time::sleep_until(start + at).await;
            tx.send(event).expect("send");
        }
        std::future::pending::<()>().await;
    };
    let ran = async {
        tokio::select! {
            ending = run_loop(&mut terminal, &mut rx, app, token, wake) => ending,
            () = feed => unreachable!("the feed never ends"),
        }
    };
    ended(LOOP_BOUND, "the loop (paused time)", ran).await
}

async fn run(
    app: &mut Script,
    events: Vec<(Duration, Event)>,
    token: &CancellationToken,
) -> io::Result<Ending> {
    run_with(app, events, token, &Notify::new()).await
}

fn input(at: u64, input: Input) -> (Duration, Event) {
    (ms(at), Event::Input(input))
}

fn paste() -> Input {
    Input::Paste("text".into())
}

/// The first frame at once; a change but a key's on the next frame of
/// the 60/s grid, several in one frame time together; none without a
/// change.
#[tokio::test(start_paused = true)]
async fn the_first_frame_comes_at_once_and_a_change_on_the_grid() {
    let mut app = Script::default();
    let events = vec![
        input(5, char_key('x')),
        input(20, paste()),
        input(25, paste()),
        input(40, char_key('x')),
        input(205, paste()),
        input(500, char_key('q')),
    ];
    let ending = run(&mut app, events, &CancellationToken::new()).await;
    assert_eq!(ending.expect("ends"), Ending::Quit);
    // 33.3 and 216.7 ms, tokio's timer rounding each up to a
    // millisecond.
    assert_eq!(app.drawn, [ms(0), ms(34), ms(217)]);
}

/// Changes every millisecond for a second, keys, pastes or the two
/// mixed: 60 frames, one a frame time, as the recipe's render interval
/// drew them.
#[tokio::test(start_paused = true)]
async fn frames_come_at_most_sixty_times_a_second() {
    let inputs: [fn(u64) -> Input; 3] = [
        |_| char_key('r'),
        |_| paste(),
        |at| if at % 3 == 0 { char_key('r') } else { paste() },
    ];
    for make in inputs {
        let mut app = Script::default();
        let mut events: Vec<_> = (1..=1_000).map(|at| input(at, make(at))).collect();
        events.push(input(1_001, char_key('q')));
        run(&mut app, events, &CancellationToken::new())
            .await
            .expect("ends");
        assert!((60..=62).contains(&app.draws), "{} frames", app.draws);
        let closest = app
            .drawn
            .windows(2)
            .map(|pair| pair[1].saturating_sub(pair[0]))
            .min()
            .expect("frames");
        assert!(closest >= ms(16), "{closest:?}");
    }
}

/// A key press's change is drawn at once, or a frame time after the
/// last frame when that came sooner; a key that changes nothing draws
/// nothing.
#[tokio::test(start_paused = true)]
async fn a_key_press_draws_at_once() {
    let mut app = Script::default();
    let events = vec![
        input(100, char_key('r')),
        input(105, char_key('r')),
        input(150, char_key('x')),
        input(300, char_key('r')),
        input(500, char_key('q')),
    ];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    assert_eq!(app.drawn, [ms(0), ms(100), ms(117), ms(300)]);
}

/// A key brings a frame already pending on the grid forward; a change
/// on the grid after a key's frame keeps a frame time from it.
#[tokio::test(start_paused = true)]
async fn a_key_brings_a_pending_frame_forward_and_the_grid_keeps_its_distance() {
    let mut app = Script::default();
    let events = vec![
        input(102, paste()),
        input(103, char_key('r')),
        input(110, char_key('r')),
        input(112, paste()),
        input(500, char_key('q')),
    ];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    // The paste's frame was due at 116.7 ms; the key drew it at 103.
    // The key at 110 waits to 119.7; the paste after it joins that
    // frame, past the grid's 116.7.
    assert_eq!(app.drawn, [ms(0), ms(103), ms(120)]);
}

/// A screen whose first frame waits draws it at its source's first
/// wake that asks for a frame, at once, with nothing drawn before;
/// without one, a frame time after the start.
#[tokio::test(start_paused = true)]
async fn a_first_frame_that_waits_comes_at_the_first_wake() {
    let token = CancellationToken::new();
    let first = |app: &Script, before: Instant| app.started.map(|at| at.duration_since(before));
    let mut app = Script {
        first_frame_waits: true,
        wake_flow: Some(Flow::Redraw),
        ..Script::default()
    };
    let wake = Notify::new();
    let woken = async {
        tokio::time::sleep(ms(5)).await;
        wake.notify_one();
        std::future::pending::<()>().await;
    };
    let before = Instant::now();
    tokio::select! {
        ending = run_with(&mut app, vec![input(100, char_key('q'))], &token, &wake) => {
            assert_eq!(ending.expect("ends"), Ending::Quit);
        }
        () = woken => unreachable!("never ends"),
    }
    assert_eq!((app.draws, first(&app, before)), (1, Some(ms(5))));
    let mut quiet = Script {
        first_frame_waits: true,
        ..Script::default()
    };
    let before = Instant::now();
    run(&mut quiet, vec![input(100, char_key('q'))], &token)
        .await
        .expect("ends");
    assert_eq!((quiet.draws, first(&quiet, before)), (1, Some(ms(17))));
}

/// A key that asked its source for a page holds its frame for the
/// source's next wake that asks for a frame, a frame time at most:
/// the page comes in that one frame. A wake that changes nothing
/// keeps it waiting; another key draws as keys do.
#[tokio::test(start_paused = true)]
async fn a_key_that_asked_for_a_page_draws_at_the_sources_wake() {
    let token = CancellationToken::new();
    let wake = Notify::new();
    let mut app = Script {
        wake_flow: Some(Flow::Redraw),
        page_at_wake: Some(1),
        ..Script::default()
    };
    let woken = async {
        tokio::time::sleep(ms(105)).await;
        wake.notify_one();
        std::future::pending::<()>().await;
    };
    let events = vec![input(100, char_key('p')), input(500, char_key('q'))];
    tokio::select! {
        ending = run_with(&mut app, events, &token, &wake) => {
            assert_eq!(ending.expect("ends"), Ending::Quit);
        }
        () = woken => unreachable!("never ends"),
    }
    assert_eq!(app.drawn, [ms(0), ms(105)]);
    // No wake: a frame time after the key.
    let mut quiet = Script::default();
    let events = vec![input(100, char_key('p')), input(500, char_key('q'))];
    run(&mut quiet, events, &token).await.expect("ends");
    assert_eq!(quiet.drawn, [ms(0), ms(117)]);
    // A wake that changes nothing doesn't end the wait; a key after
    // it draws at once.
    let mut unchanged = Script::default();
    let wake = Notify::new();
    let woken = async {
        tokio::time::sleep(ms(103)).await;
        wake.notify_one();
        std::future::pending::<()>().await;
    };
    let events = vec![
        input(100, char_key('p')),
        input(108, char_key('r')),
        input(500, char_key('q')),
    ];
    tokio::select! {
        ending = run_with(&mut unchanged, events, &token, &wake) => {
            assert_eq!(ending.expect("ends"), Ending::Quit);
        }
        () = woken => unreachable!("never ends"),
    }
    assert_eq!(
        (unchanged.wakes.len(), unchanged.drawn.as_slice()),
        (1, [ms(0), ms(108)].as_slice())
    );
}

/// A wake with other changes (a busy follow's lines) doesn't end the
/// hold while the page is still awaited: the frame comes with the page.
#[tokio::test(start_paused = true)]
async fn a_held_key_frame_waits_for_its_page_past_other_changes() {
    let token = CancellationToken::new();
    let wake = Notify::new();
    let mut app = Script {
        wake_flow: Some(Flow::Redraw),
        page_at_wake: Some(2),
        ..Script::default()
    };
    let woken = async {
        tokio::time::sleep(ms(103)).await;
        wake.notify_one();
        tokio::time::sleep(ms(5)).await;
        wake.notify_one();
        std::future::pending::<()>().await;
    };
    let events = vec![input(100, char_key('p')), input(500, char_key('q'))];
    tokio::select! {
        ending = run_with(&mut app, events, &token, &wake) => {
            assert_eq!(ending.expect("ends"), Ending::Quit);
        }
        () = woken => unreachable!("never ends"),
    }
    assert_eq!(
        (app.wakes.len(), app.drawn.as_slice()),
        (2, [ms(0), ms(108)].as_slice())
    );
}

/// A held key's frame keeps a frame already due sooner on the grid.
#[tokio::test(start_paused = true)]
async fn a_held_key_keeps_a_sooner_frame() {
    let mut app = Script::default();
    let events = vec![
        input(105, paste()),
        input(106, char_key('p')),
        input(500, char_key('q')),
    ];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    // The paste's frame on the grid at 116.7 ms, not the key's limit
    // at 122.7.
    assert_eq!(app.drawn, [ms(0), ms(117)]);
}

/// The page's frame, when the wake comes within a frame time of the
/// last frame, keeps a frame time from it, as a key's frame does.
#[tokio::test(start_paused = true)]
async fn a_held_key_frame_keeps_a_frame_time_from_the_last() {
    let token = CancellationToken::new();
    let wake = Notify::new();
    let mut app = Script {
        wake_flow: Some(Flow::Redraw),
        page_at_wake: Some(1),
        ..Script::default()
    };
    let woken = async {
        tokio::time::sleep(ms(106)).await;
        wake.notify_one();
        std::future::pending::<()>().await;
    };
    let events = vec![
        input(100, char_key('r')),
        input(102, char_key('p')),
        input(500, char_key('q')),
    ];
    tokio::select! {
        ending = run_with(&mut app, events, &token, &wake) => {
            assert_eq!(ending.expect("ends"), Ending::Quit);
        }
        () = woken => unreachable!("never ends"),
    }
    assert_eq!(app.drawn, [ms(0), ms(100), ms(117)]);
}

/// An idle screen: one frame, no tick, the loop waiting on nothing
/// but its events (paused time stays where it is, so a wake would
/// draw or tick).
#[tokio::test(start_paused = true)]
async fn an_idle_screen_draws_once_and_never_ticks() {
    let mut app = Script::default();
    let events = vec![input(60_000, char_key('q'))];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    assert_eq!((app.draws, app.ticks.len()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn the_frame_is_what_the_app_draws() {
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).expect("test terminal");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = Script::default();
    let token = CancellationToken::new();
    let ran = tokio::time::timeout(
        ms(100),
        run_loop(&mut terminal, &mut rx, &mut app, &token, &Notify::new()),
    )
    .await;
    assert!(ran.is_err(), "the loop waits for input");
    terminal
        .backend()
        .assert_buffer_lines(["draw 1              ", "                    "]);
    tx.send(Event::Input(char_key('q'))).expect("send");
    let ending = ended(
        LOOP_BOUND,
        "the loop (paused time)",
        run_loop(&mut terminal, &mut rx, &mut app, &token, &Notify::new()),
    )
    .await;
    assert_eq!(ending.expect("ends"), Ending::Quit);
}

#[tokio::test(start_paused = true)]
async fn ctrl_c_interrupts_without_reaching_the_app() {
    let mut app = Script::default();
    let events = vec![
        input(1, key(KeyCode::Char('c'), KeyModifiers::NONE)),
        input(
            2,
            key(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
        ),
        input(3, char_key('q')),
    ];
    let ending = run(&mut app, events, &CancellationToken::new()).await;
    assert_eq!(ending.expect("ends"), Ending::Interrupted);
    assert_eq!(app.inputs, [key(KeyCode::Char('c'), KeyModifiers::NONE)]);
}

/// The viewer on the loop: a source's page reaches it through the
/// wake, and Ctrl-C ends the run as interrupted (sb exits 130, tui
/// decision 13) with the source still open until the viewer goes.
#[tokio::test]
async fn the_viewer_takes_wakes_and_ctrl_c_interrupts_it() {
    use crate::line::Format;
    use crate::source::{Event as SourceEvent, PageKind};
    use crate::testing::{fake_source, line, position};
    use crate::viewer::{Kind, Viewer};

    let wake = Arc::new(Notify::new());
    let mut fake = None;
    let format = Format::new(jiff::tz::TimeZone::UTC, sb_cli_core::theme::Theme::plain());
    let mut viewer = Viewer::open("app", Kind::Service, format, Arc::clone(&wake), |outbox| {
        let (handle, source) = fake_source(outbox);
        fake = Some(source);
        handle
    });
    let fake = fake.expect("opened");
    assert!(fake.send(SourceEvent::Page {
        kind: PageKind::Tail,
        lines: vec![line(1, "hello")],
        oldest: Some(position(1)),
        newest: Some(position(1)),
        more_older: false,
        more_newer: false,
    }));
    let mut terminal = Terminal::new(TestBackend::new(30, 5)).expect("test terminal");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let token = CancellationToken::new();
    let ran = tokio::time::timeout(
        ms(200),
        run_loop(&mut terminal, &mut rx, &mut viewer, &token, &wake),
    )
    .await;
    assert!(ran.is_err(), "the loop waits for input");
    tx.send(Event::Input(key(KeyCode::Char('c'), KeyModifiers::CONTROL)))
        .expect("send");
    let ending = ended(
        REAL_LOOP_BOUND,
        "the loop",
        run_loop(&mut terminal, &mut rx, &mut viewer, &token, &wake),
    )
    .await;
    assert_eq!(ending.expect("ends"), Ending::Interrupted);
    terminal.backend().assert_buffer_lines([
        "app  service  following       ",
        "--- start of log ---          ",
        "hello                         ",
        "--- following ---             ",
        "Esc back       ? keys · q quit",
    ]);
    assert_eq!(viewer.leave(), None);
}

#[tokio::test(start_paused = true)]
async fn ctrl_with_another_key_reaches_the_app() {
    let mut app = Script::default();
    let events = vec![
        input(1, key(KeyCode::Char('d'), KeyModifiers::CONTROL)),
        input(2, char_key('q')),
    ];
    assert_eq!(
        run(&mut app, events, &CancellationToken::new())
            .await
            .expect("ends"),
        Ending::Quit
    );
    assert_eq!(app.inputs.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_token_ends_the_run_before_waiting_events() {
    let token = CancellationToken::new();
    token.cancel();
    let mut app = Script::default();
    let ending = run(&mut app, vec![input(0, char_key('q'))], &token).await;
    assert_eq!(ending.expect("ends"), Ending::Cancelled);
    assert_eq!(app.inputs, [] as [Input; 0]);
}

#[tokio::test]
async fn a_token_cancelled_while_waiting_ends_the_run() {
    let token = CancellationToken::new();
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).expect("test terminal");
    let (_tx, mut rx) = mpsc::unbounded_channel();
    let mut app = Script::default();
    let cancel = token.clone();
    let wake = Notify::new();
    let (ending, ()) = ended(REAL_LOOP_BOUND, "the loop", async {
        tokio::join!(
            run_loop(&mut terminal, &mut rx, &mut app, &token, &wake),
            async move {
                tokio::task::yield_now().await;
                cancel.cancel();
            }
        )
    })
    .await;
    assert_eq!(ending.expect("ends"), Ending::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn a_failed_read_is_the_error() {
    let mut app = Script::default();
    let failed = Event::Failed(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
    let err = run(
        &mut app,
        vec![(ms(1), failed), input(2, char_key('q'))],
        &CancellationToken::new(),
    )
    .await
    .expect_err("fails");
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
}

#[tokio::test]
async fn the_event_task_ending_is_an_error() {
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).expect("test terminal");
    let (tx, mut rx) = mpsc::unbounded_channel();
    drop(tx);
    let mut app = Script::default();
    let err = ended(
        REAL_LOOP_BOUND,
        "the loop",
        run_loop(
            &mut terminal,
            &mut rx,
            &mut app,
            &CancellationToken::new(),
            &Notify::new(),
        ),
    )
    .await
    .expect_err("fails");
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
}

/// A tick comes at the 4/s grid's first time at or after the one
/// asked for, and can ask for a frame; then the next asked for.
#[tokio::test(start_paused = true)]
async fn a_tick_comes_on_the_grid_when_asked_and_can_ask_for_a_frame() {
    let start = Instant::now();
    let mut app = Script {
        tick_flow: Some(Flow::Redraw),
        tick_at: Some(start + ms(1_100)),
        tick_again: Some(ms(5_000)),
        ..Script::default()
    };
    let events = vec![input(13_000, char_key('q'))];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    let at: Vec<_> = app.ticks.iter().map(|t| t.duration_since(start)).collect();
    assert_eq!(at, [ms(1_250), ms(6_250), ms(11_250)]);
    assert_eq!(app.draws, 4, "the first frame and one a tick");
}

/// A tick asked for before the loop starts comes at once.
#[tokio::test(start_paused = true)]
async fn a_tick_asked_for_in_the_past_comes_at_once() {
    let start = Instant::now();
    tokio::time::advance(ms(10)).await;
    let mut app = Script {
        tick_at: Some(start),
        ..Script::default()
    };
    let events = vec![input(100, char_key('q'))];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    assert_eq!(app.ticks, [start + ms(10)]);
}

/// A wake waiting with input: the input first, then one wake for
/// any number of notifies, which can ask for a frame.
#[tokio::test(start_paused = true)]
async fn a_wake_comes_after_waiting_input_and_can_ask_for_a_frame() {
    let mut app = Script {
        wake_flow: Some(Flow::Redraw),
        ..Script::default()
    };
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).expect("test terminal");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let wake = Notify::new();
    wake.notify_one();
    wake.notify_one();
    tx.send(Event::Input(char_key('x'))).expect("send");
    let token = CancellationToken::new();
    let ran = tokio::time::timeout(
        ms(300),
        run_loop(&mut terminal, &mut rx, &mut app, &token, &wake),
    )
    .await;
    assert!(ran.is_err(), "the loop waits for more");
    assert_eq!(app.wakes, [1], "after the input, once");
    assert_eq!(app.draws, 2, "the first frame, then the wake's");
    tx.send(Event::Input(char_key('q'))).expect("send");
    let ending = ended(
        LOOP_BOUND,
        "the loop (paused time)",
        run_loop(&mut terminal, &mut rx, &mut app, &token, &wake),
    )
    .await;
    assert_eq!(ending.expect("ends"), Ending::Quit);
}

#[tokio::test(start_paused = true)]
async fn a_wake_can_quit() {
    let mut app = Script {
        wake_flow: Some(Flow::Quit),
        ..Script::default()
    };
    let wake = Notify::new();
    wake.notify_one();
    let ending = run_with(&mut app, Vec::new(), &CancellationToken::new(), &wake).await;
    assert_eq!(ending.expect("ends"), Ending::Quit);
}

#[tokio::test(start_paused = true)]
async fn a_tick_can_quit() {
    let mut app = Script {
        tick_flow: Some(Flow::Quit),
        tick_at: Some(Instant::now()),
        ..Script::default()
    };
    let ending = run(&mut app, Vec::new(), &CancellationToken::new()).await;
    assert_eq!(ending.expect("ends"), Ending::Quit);
}

/// A resize asks for a frame whatever the screen says; focus doesn't.
#[tokio::test(start_paused = true)]
async fn a_resize_asks_for_a_frame() {
    let mut app = Script::default();
    let events = vec![
        input(5, Input::Resize(30, 3)),
        input(50, Input::FocusGained),
        input(100, char_key('q')),
    ];
    run(&mut app, events, &CancellationToken::new())
        .await
        .expect("ends");
    assert_eq!(app.drawn, [ms(0), ms(17)]);
}

/// Collect what the event task sends until it stops.
async fn sent(input: Vec<io::Result<Input>>) -> Vec<Event> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    ended(
        LOOP_BOUND,
        "the event task (paused time)",
        read_events(stream::iter(input), tx, Arc::default()),
    )
    .await;
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test(start_paused = true)]
async fn only_pressed_keys_are_sent_and_the_input_ending_is_the_last_event() {
    let release = KeyEvent::new_with_kind_and_state(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
        KeyEventState::NONE,
    );
    let repeat =
        KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Repeat);
    let events = sent(vec![
        Ok(Input::Key(release)),
        Ok(Input::Key(repeat)),
        Ok(char_key('b')),
        Ok(Input::FocusLost),
    ])
    .await;
    let inputs: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Input(input) => Some(input.clone()),
            Event::Failed(_) => None,
        })
        .collect();
    assert_eq!(inputs, [char_key('b'), Input::FocusLost]);
    assert!(
        matches!(events.last(), Some(Event::Failed(err)) if err.kind() == io::ErrorKind::UnexpectedEof),
        "{events:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_read_error_is_sent_and_ends_the_task() {
    let events = sent(vec![
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "no")),
        Ok(char_key('b')),
    ])
    .await;
    assert!(
        matches!(events.last(), Some(Event::Failed(err)) if err.kind() == io::ErrorKind::PermissionDenied),
        "{events:?}"
    );
    assert!(!events.iter().any(|event| matches!(event, Event::Input(_))));
}

/// A mouse report's time is kept for the exit drain; a key's isn't.
#[tokio::test]
async fn the_event_task_keeps_the_last_mouse_reports_time() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mouse = Arc::new(Mutex::new(None));
    let (tx, _rx) = mpsc::unbounded_channel();
    ended(
        REAL_LOOP_BOUND,
        "the event task",
        read_events(stream::iter([Ok(char_key('a'))]), tx, Arc::clone(&mouse)),
    )
    .await;
    assert_eq!(*mouse.lock().expect("lock"), None);
    let report = Input::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: 1,
        row: 1,
        modifiers: KeyModifiers::NONE,
    });
    let before = std::time::Instant::now();
    let (tx, _rx) = mpsc::unbounded_channel();
    ended(
        REAL_LOOP_BOUND,
        "the event task",
        read_events(stream::iter([Ok(report)]), tx, Arc::clone(&mouse)),
    )
    .await;
    let at = mouse.lock().expect("lock").expect("kept");
    assert!(at >= before);
}

/// The drain's end: the answer to the status query (`ESC [ ? ... c`),
/// whole or split, after mouse reports or not; nothing else ends it,
/// a secondary attributes answer (`ESC [ > ... c`) included.
#[test]
fn the_status_querys_answer_is_found_in_the_input() {
    let found = |chunks: &[&[u8]]| {
        let mut parser = anstyle_parse::Parser::<anstyle_parse::DefaultCharAccumulator>::new();
        let mut answer = Answer(false);
        for chunk in chunks {
            for &byte in *chunk {
                parser.advance(&mut answer, byte);
            }
        }
        answer.0
    };
    assert!(found(&[b"\x1b[?62;22c"]));
    assert!(found(&[b"\x1b[?1;2c"]));
    assert!(found(&[
        b"\x1b[<35;10;5M\x1b[<35;11;5M",
        b"\x1b[?6",
        b"2;c"
    ]));
    assert!(found(&[b"typed c\x1b[A\x1b[?65;1;9c"]));
    assert!(!found(&[b"\x1b[<35;10;5M\x1b[<0;10;5m"]));
    assert!(!found(&[b"c\x1b[c"]));
    assert!(!found(&[b"\x1b[>0;95;0c"]));
    assert!(!found(&[b"\x1b[?62;22"]));
}

/// The event task sends input only: no tick or render of its own.
#[tokio::test(start_paused = true)]
async fn the_event_task_sends_nothing_without_input() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(read_events(stream::pending(), tx, Arc::default()));
    tokio::time::sleep(Duration::from_secs(10)).await;
    task.abort();
    std::assert_matches!(rx.try_recv(), Err(_));
}

#[tokio::test(start_paused = true)]
async fn the_task_stops_when_the_loop_goes() {
    let (tx, rx) = mpsc::unbounded_channel();
    drop(rx);
    // Returns at its first send instead of running forever.
    let input = stream::iter([Ok(char_key('b'))]).chain(stream::pending());
    ended(
        LOOP_BOUND,
        "the event task, its loop gone, (paused time)",
        read_events(input, tx, Arc::default()),
    )
    .await;
}

/// What reaches the terminal, each write as it came.
#[derive(Clone, Default)]
struct Writes(Arc<Mutex<Vec<Vec<u8>>>>);

impl io::Write for Writes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Writes {
    fn taken(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A full 240x70 frame of styled text is one write, and so is the
/// next one that changes every cell.
#[test]
fn a_frame_is_one_write() {
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line as TextLine, Span};
    use ratatui::{TerminalOptions, Viewport};

    let writes = Writes::default();
    let area = ratatui::layout::Rect::new(0, 0, 240, 70);
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(framed(writes.clone())),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .expect("terminal");
    for round in 0..2_u8 {
        terminal
            .draw(|frame| {
                let lines: Vec<TextLine<'_>> = (0..70_u8)
                    .map(|row| {
                        let colour = Color::Indexed(row.wrapping_add(round));
                        let text = format!("{round}{row:>3} ").repeat(48);
                        TextLine::from(Span::styled(text, Style::new().fg(colour)))
                    })
                    .collect();
                frame.render_widget(Paragraph::new(lines), frame.area());
            })
            .expect("draws");
        let taken = writes.taken();
        assert_eq!(taken.len(), 1, "round {round}");
        assert!(taken[0].len() > 16_800, "every cell: {}", taken[0].len());
    }
}

/// The rows erased at the exit are one write, crossterm's `MoveTo`
/// and `Clear(CurrentLine)` for each row, then the cursor home.
#[test]
fn the_exit_erases_every_row_in_one_write() {
    let writes = Writes::default();
    let mut backend = CrosstermBackend::new(framed(writes.clone()));
    erase(&mut backend, 70).expect("erases");
    let mut expected = String::new();
    for row in 0..70 {
        MoveTo(0, row).write_ansi(&mut expected).expect("write");
        Clear(ClearType::CurrentLine)
            .write_ansi(&mut expected)
            .expect("write");
    }
    MoveTo(0, 0).write_ansi(&mut expected).expect("write");
    assert_eq!(writes.taken(), [expected.into_bytes()]);
}

#[test]
fn the_restore_sequence_turns_the_mouse_off_leaves_the_screen_and_shows_the_cursor() {
    let sequence = restore_sequence();
    let mut expected = String::new();
    DisableMouseCapture
        .write_ansi(&mut expected)
        .expect("write");
    DisableBracketedPaste
        .write_ansi(&mut expected)
        .expect("write");
    for row in 0..ERASED_ROWS {
        MoveTo(0, row).write_ansi(&mut expected).expect("write");
        Clear(ClearType::CurrentLine)
            .write_ansi(&mut expected)
            .expect("write");
    }
    MoveTo(0, 0).write_ansi(&mut expected).expect("write");
    LeaveAlternateScreen
        .write_ansi(&mut expected)
        .expect("write");
    Show.write_ansi(&mut expected).expect("write");
    assert_eq!(sequence, expected);
    // The mouse modes crossterm turns on, then the screen and cursor.
    for code in [
        "\x1b[?1000l",
        "\x1b[?1006l",
        "\x1b[?2004l",
        "\x1b[?1049l",
        "\x1b[?25h",
    ] {
        assert!(sequence.contains(code), "{code:?} in {sequence:?}");
    }
}
