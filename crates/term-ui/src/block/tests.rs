use std::sync::{Arc, Mutex};

use sb_cli_core::cancel::Shutdown;
use sb_cli_core::exit::Exit;

use super::*;
use crate::{Labels, Options, Runner};

/// What the block shows (shared with its render), and the frames
/// it was rendered for.
#[derive(Clone, Default)]
struct Shown {
    text: Arc<Mutex<String>>,
    frames: Arc<Mutex<Vec<BlockFrame>>>,
}

impl Shown {
    fn set(&self, text: &str) {
        *self.text.lock().expect("text") = text.to_owned();
    }

    fn frames(&self) -> Vec<BlockFrame> {
        self.frames.lock().expect("frames").clone()
    }

    /// A block on `screen` drawing the text, `interrupted` in place
    /// of `{spinner}` once a signal interrupted the run, and `{rule}`
    /// as a rule the frame's width.
    fn block(&self, screen: &Screen) -> Block {
        let shown = self.clone();
        Block::new(move |frame| {
            shown.frames.lock().expect("frames").push(*frame);
            let mark = if frame.interrupted {
                "interrupted"
            } else {
                frame.spinner
            };
            shown
                .text
                .lock()
                .expect("text")
                .replace("{spinner}", mark)
                .replace("{rule}", &"-".repeat(frame.width))
        })
        .on(screen.clone())
    }
}

fn start(shown: &Shown, screen: &Screen, shutdown: &Shutdown) -> Runner {
    Runner::start_block(
        "sb demo",
        shutdown,
        None,
        Options::default(),
        shown.block(screen),
    )
}

/// Each line at most once in `lines`, blank lines aside.
fn once_each(lines: &[String]) -> bool {
    let mut seen = std::collections::HashSet::new();
    lines
        .iter()
        .filter(|line| !line.is_empty())
        .all(|line| seen.insert(line))
}

/// The block is drawn in place as its text changes, under what was
/// on the screen, and leaves nothing at a happy end: no title, no
/// tree, the earlier lines kept.
#[tokio::test]
async fn a_block_is_drawn_in_place_and_cleared_at_the_end() {
    let screen = Screen::new(12, 40);
    let mut other = screen.clone();
    other.write_all(b"$ earlier\n").expect("write");
    let shown = Shown::default();
    shown.set("Disk write\n1st run  {spinner} running");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("Run 1", "Ran 1").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert_eq!(
        screen.rows()[..3],
        ["$ earlier", "Disk write", "1st run  ⠋ running"],
    );
    shown.set("Disk write\n1st run  800.0 MB/s\n2nd run  {spinner} running");
    run.step(Labels::new("Run 2", "Ran 2").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert_eq!(
        screen.rows()[..4],
        [
            "$ earlier",
            "Disk write",
            "1st run  800.0 MB/s",
            "2nd run  ⠋ running"
        ],
    );
    run.finish();
    assert_eq!(screen.rows()[0], "$ earlier");
    assert!(
        screen.rows()[1..].iter().all(String::is_empty),
        "{:#?}",
        screen.rows()
    );
    assert_eq!(screen.cursor(), (1, 0));
}

/// The render gets the screen's size, its colour (none on a plain
/// screen), the tree's spinner standing still on a test screen, and no
/// interruption.
#[tokio::test]
async fn the_render_gets_the_frame() {
    for colour in [true, false] {
        let screen = Screen::new(30, 100);
        let screen = if colour { screen.coloured() } else { screen };
        let shown = Shown::default();
        shown.set("x");
        let run = start(&shown, &screen, &Shutdown::new());
        run.finish();
        let frames = shown.frames();
        assert_ne!(frames, []);
        assert!(frames.iter().all(|frame| *frame
            == BlockFrame {
                width: 100,
                rows: 30,
                colour,
                spinner: "⠋",
                interrupted: false,
            }));
    }
}

/// `suspend` writes what it is given above the block, which is then
/// drawn again below it: no line twice, no blank frame between.
#[tokio::test]
async fn suspend_prints_above_the_block() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("System\nCPU  {spinner} checking");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("Read", "Read").transient(), async |_| Ok(()))
        .await
        .expect("step");
    let mut out = screen.clone();
    let before = screen.block_bytes();
    run.suspend(|| {
        shown.set("\nDisk write\n1st run  {spinner} running");
        out.write_all(b"System\nCPU  AMD\n").expect("write");
    });
    assert_eq!(
        screen.rows()[..5],
        ["System", "CPU  AMD", "", "Disk write", "1st run  ⠋ running"],
    );
    assert!(screen.block_bytes() > before);
    run.finish();
    assert_eq!(screen.rows()[..2], ["System", "CPU  AMD"]);
    assert!(screen.rows()[2..].iter().all(String::is_empty));
}

/// A frame whose lines didn't change writes nothing
/// (`console_static_text` compares them), so the bytes follow what
/// changes.
#[tokio::test]
async fn an_unchanged_frame_writes_nothing() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("Speedtest\nTokyo  {spinner} testing");
    let mut run = start(&shown, &screen, &Shutdown::new());
    let mut drawn = 0;
    run.step(Labels::new("A", "A").transient(), async |_| {
        drawn = screen.block_bytes();
        Ok(())
    })
    .await
    .expect("step");
    run.step(Labels::new("B", "B").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert!(drawn > 0);
    assert_eq!(screen.block_bytes(), drawn, "the same lines, again");
    run.finish();
}

/// Ctrl-C: the last frame stays, drawn with the interruption, the
/// cursor below it, and no tree is printed (cli-core's block says
/// "interrupted").
#[tokio::test]
async fn an_interrupted_run_keeps_its_last_frame() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("Disk write\n1st run  {spinner}");
    let shutdown = Shutdown::new();
    let mut run = start(&shown, &screen, &shutdown);
    let result: Result<(), Exit> = run
        .step(Labels::new("Run 1", "Ran 1").transient(), async |_| {
            shutdown.signalled(2);
            anyhow::bail!("interrupted")
        })
        .await;
    std::assert_matches!(result, Err(_));
    drop(run);
    assert_eq!(
        screen.rows()[..3],
        ["Disk write", "1st run  interrupted", ""],
    );
    assert!(!screen.rows().iter().any(|row| row.contains("sb demo")));
    assert_eq!(screen.cursor(), (2, 0));
}

/// A failed step: the block is cleared (its spinner would say the
/// measurement goes on) and the tree is printed, as any failed run's,
/// with the error.
#[tokio::test]
async fn a_failed_run_prints_the_tree_in_place_of_the_block() {
    let screen = Screen::new(16, 60);
    let shown = Shown::default();
    shown.set("System\nCPU  {spinner} checking");
    let mut run = start(&shown, &screen, &Shutdown::new());
    let result: Result<(), Exit> = run
        .step(
            Labels::new("Reading system information", "Read").transient(),
            async |_| anyhow::bail!("/proc/meminfo unreadable"),
        )
        .await;
    std::assert_matches!(result, Err(_));
    run.finish();
    let rows = screen.rows();
    assert_eq!(rows[0], "sb demo", "{rows:#?}");
    assert!(
        rows[1].contains("✗ Reading system information"),
        "{rows:#?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("checking")),
        "{rows:#?}"
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("/proc/meminfo unreadable"))
    );
}

/// Widened, the block is drawn again at the new width in place; the
/// lines above it stay, each once.
#[tokio::test]
async fn a_widened_screen_redraws_the_block_in_place() {
    let screen = Screen::new(12, 40);
    let mut other = screen.clone();
    other.write_all(b"one\ntwo\n").expect("write");
    let shown = Shown::default();
    shown.set("Speedtest\n{rule}\nTokyo  {spinner}");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
        .await
        .expect("step");
    screen.resize(12, 70);
    run.step(Labels::new("B", "B").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert_eq!(
        screen.rows()[..5],
        [
            "one",
            "two",
            "Speedtest",
            "-".repeat(70).as_str(),
            "Tokyo  ⠋"
        ],
    );
    let history = screen.history();
    assert!(once_each(&history), "{history:#?}");
    assert_eq!(history[..3], ["one", "two", "Speedtest"], "{history:#?}");
    run.finish();
}

/// Narrowed on a screen that cuts its lines (vt100, as xterm), the
/// block is drawn again at the new width with no copy left. Its lines
/// within the new width: nothing above it is touched. A line wider
/// than the new width counts as two rows when the crate wraps the last
/// frame again, so the move up overshoots by one row a wide line, and
/// that many rows above the block are cleared (term-ui spec, "Live
/// block", the known limit).
#[tokio::test]
async fn a_narrowed_screen_that_cuts_lines_keeps_no_copy() {
    for (text, kept) in [
        (
            "Speedtest\n{rule}\nTokyo  {spinner}",
            ["one", "two", "three"].as_slice(),
        ),
        (
            "Speedtest\n------------------------------\nTokyo  {spinner}",
            &["one", "two", "three"],
        ),
    ] {
        let screen = Screen::new(12, 40);
        let mut other = screen.clone();
        other.write_all(b"one\ntwo\nthree\n").expect("write");
        let shown = Shown::default();
        shown.set(text);
        let mut run = start(&shown, &screen, &Shutdown::new());
        run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
            .await
            .expect("step");
        screen.resize(12, 32);
        run.step(Labels::new("B", "B").transient(), async |_| Ok(()))
            .await
            .expect("step");
        let rows = screen.rows();
        let at = rows
            .iter()
            .position(|row| row == "Speedtest")
            .expect("heading");
        assert!(once_each(&screen.history()), "{rows:#?}");
        assert_eq!(rows[at + 2], "Tokyo  ⠋", "{rows:#?}");
        let above: Vec<&str> = rows[..at].iter().map(String::as_str).collect();
        let lost = usize::from(text.contains("{rule}"));
        assert_eq!(above, kept[..kept.len() - lost], "{rows:#?}");
        run.finish();
    }
}

/// Taller than the screen, only its bottom rows are drawn (the crate
/// cuts from the top), so the row being measured stays in view.
#[tokio::test]
async fn a_block_taller_than_the_screen_shows_its_bottom_rows() {
    let screen = Screen::new(4, 40);
    let shown = Shown::default();
    shown.set("Speedtest\nnode 1\nnode 2\nnode 3\nnode 4\nnode 5  {spinner}");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert_eq!(screen.rows(), ["node 2", "node 3", "node 4", "node 5  ⠋"]);
    run.finish();
}

/// A frame tick that finds the size changed draws nothing; the next
/// tick draws at the size it settled on (the crate's example and
/// Deno debounce a resize).
#[tokio::test]
async fn a_tick_waits_while_the_size_changes() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("{rule}");
    let mut area = BlockArea::new(shown.block(&screen), &Shutdown::new(), false);
    area.tick();
    assert_eq!(screen.rows()[0], "-".repeat(40));
    screen.resize(12, 50);
    let before = screen.block_bytes();
    area.tick();
    assert_eq!(screen.block_bytes(), before, "a changed size: no frame");
    area.tick();
    assert_eq!(screen.rows()[0], "-".repeat(50));
}

/// Paused below, the block is cleared; the next step draws it again.
#[tokio::test]
async fn a_pause_below_clears_the_block() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("Block {spinner}");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
        .await
        .expect("step");
    run.pause_below();
    assert!(screen.rows().iter().all(String::is_empty));
    run.step(Labels::new("B", "B").transient(), async |_| Ok(()))
        .await
        .expect("step");
    assert_eq!(screen.rows()[0], "Block ⠋");
    run.finish();
}

/// A panic in `suspend`'s closure still ends the synchronized
/// update, so the terminal isn't left holding its frames.
#[test]
fn a_panic_while_suspended_ends_the_update() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("x");
    let mut area = BlockArea::new(shown.block(&screen), &Shutdown::new(), false);
    area.draw();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        area.suspend(|| panic!("in the closure"));
    }));
    std::assert_matches!(panicked, Err(_));
    let written = String::from_utf8(screen.block_written()).expect("utf-8");
    // DEC 2026's begin and end, as crossterm writes them.
    let (_, after) = written.rsplit_once("\x1b[?2026h").expect("a begin");
    assert!(after.ends_with("\x1b[?2026l"), "{after:?}");
}

/// The render's text is sanitised as every line term-ui draws:
/// a title, a clipboard write and a screen clear never reach the
/// terminal; SGR does when colour is on and the profile keeps codes.
#[tokio::test]
async fn the_blocks_text_is_sanitised() {
    for colour in [false, true] {
        let screen = Screen::new(12, 60);
        let screen = if colour { screen.coloured() } else { screen };
        let shown = Shown::default();
        shown.set("\x1b]0;title\x07\x1b]52;c;aGk=\x07\x1b[2J\x1b[31mred\x1b[0m\nok");
        let run = start(&shown, &screen, &Shutdown::new());
        let written = String::from_utf8(screen.block_written()).expect("utf-8");
        for bad in ["\x1b]0;", "\x1b]52;", "\x1b[2J"] {
            assert!(!written.contains(bad), "{bad:?} in {written:?}");
        }
        let codes = crate::keeps_codes(colour, sb_cli_core::theme::current().profile());
        assert_eq!(written.contains("\x1b[31m"), codes, "{written:?}");
        assert_eq!(screen.rows()[..2], ["red", "ok"]);
        run.finish();
    }
}

/// Paused, `suspend` runs its closure alone: the block, cleared by
/// the pause, isn't drawn again until the next step.
#[tokio::test]
async fn suspend_while_paused_runs_the_closure_alone() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("Block {spinner}");
    let mut run = start(&shown, &screen, &Shutdown::new());
    run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
        .await
        .expect("step");
    run.pause_below();
    let before = screen.block_bytes();
    let mut out = screen.clone();
    run.suspend(|| out.write_all(b"printed\n").expect("write"));
    assert_eq!(screen.block_bytes(), before);
    assert_eq!(screen.rows()[0], "printed");
    run.finish();
}

/// A tree runner's `suspend` is indicatif's: the live area cleared,
/// the closure run, and the live tree drawn again after it.
#[tokio::test]
async fn a_tree_runners_suspend_runs_the_closure() {
    let term = indicatif::InMemoryTerm::new(12, 60);
    let options = Options {
        target: crate::Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let mut run = Runner::start("sb demo", &Shutdown::new(), None, options);
    run.step(Labels::new("Reading", "Read"), async |_| Ok(()))
        .await
        .expect("step");
    let _ = term.moves_since_last_check();
    let mut ran = false;
    run.suspend(|| ran = true);
    assert!(ran);
    // indicatif cleared the live area and drew it again.
    assert_ne!(term.moves_since_last_check(), "");
    assert!(term.contents().contains("Read"), "{}", term.contents());
    run.finish();
}

/// The spinner moves a glyph a frame tick, round the tree's ten.
#[test]
fn the_spinner_moves_a_glyph_a_tick() {
    assert_eq!(spinner(0), "⠋");
    assert_eq!(spinner(3), "⠸");
    assert_eq!(spinner(13), "⠸");
}

/// A block draws on stderr unless it has a test screen; it debugs
/// without its render.
#[test]
fn a_block_draws_on_stderr_without_a_screen() {
    let shutdown = Shutdown::new();
    let on_stderr = BlockArea::new(Block::new(|_| String::new()), &shutdown, false);
    assert!(on_stderr.on_stderr());
    let screen = Screen::new(4, 20);
    let on_screen = BlockArea::new(Block::new(|_| String::new()).on(screen), &shutdown, false);
    assert!(!on_screen.on_stderr());
    assert_eq!(
        format!("{:?}", Block::new(|_| String::new())),
        "Block { .. }"
    );
    assert_eq!(format!("{:?}", Screen::new(4, 20)), "Screen((4, 20))");
}

/// A block's frames move at its own pace, 120 ms, not the tree's.
#[tokio::test(start_paused = true)]
async fn the_frames_move_every_120_ms() {
    let screen = Screen::new(12, 40);
    let shown = Shown::default();
    shown.set("x");
    let run = start(&shown, &screen, &Shutdown::new());
    let at_start = shown.frames().len();
    tokio::time::sleep(BLOCK_FRAME * 10 + BLOCK_FRAME / 2).await;
    // The interval's first tick is at once, then one a frame.
    assert_eq!(shown.frames().len() - at_start, 11);
    run.finish();
}

/// Plain (stderr not a terminal, as under the test runner), the
/// block is never rendered.
#[tokio::test]
async fn a_plain_run_never_renders_the_block() {
    let shown = Shown::default();
    let rendered = Arc::clone(&shown.frames);
    let block = Block::new(move |frame| {
        rendered.lock().expect("frames").push(*frame);
        String::new()
    });
    let hidden = indicatif::ProgressDrawTarget::stderr().is_hidden();
    let mut run = Runner::start_block("sb demo", &Shutdown::new(), None, Options::default(), block);
    // Transient, so a plain run prints nothing either.
    run.step(Labels::new("A", "A").transient(), async |_| Ok(()))
        .await
        .expect("step");
    run.finish();
    assert_eq!(shown.frames().is_empty(), hidden);
}
