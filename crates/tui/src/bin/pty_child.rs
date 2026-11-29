//! The child of sb-tui's PTY tests (`tests/term.rs`): the screen on a
//! current-thread runtime, as sb runs it, with keys that quit, panic,
//! panic on another thread or block the runtime, or the harness's own
//! baseline. A binary of its own: cargo builds it for the integration
//! tests, which start it as `CARGO_BIN_EXE_tui-pty-child`
//! (<https://doc.rust-lang.org/cargo/reference/environment-variables.html#environment-variables-cargo-sets-for-crates>),
//! as term-ui's tests run its `demo`. sb's build takes sb-tui's library
//! alone, so never includes it. Why not behind the `testing` feature:
//! that needs sb-tui as its own dev-dependency, an edge deny.toml's
//! wrappers for sb-tui don't allow.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode};
use ratatui::Frame;
use ratatui::widgets::Paragraph;
use sb_cli_core::cancel::Shutdown;
use sb_cli_core::exit::finish_run;
use sb_cli_core::log::RunLog;
use sb_tui::{App, Flow, Tui};

/// The child's mode: `screen`, `dropped` (the screen dropped instead of
/// left) or `baseline` (raw mode and a plain read loop).
const CHILD: &str = "SB_TUI_CHILD";
/// The run log's directory.
const LOG_DIR: &str = "SB_TUI_LOG";
/// Set: the screen is on `/dev/tty` (`Tui::on_tty`).
const ON_TTY: &str = "SB_TUI_ON_TTY";

/// Counts keys and shows the count; `q` quits, `p` panics, `t` panics on
/// another thread and exits, `s` blocks the runtime's thread (a stuck
/// screen, for the forced exit).
struct Keys(usize);

impl App for Keys {
    fn input(&mut self, input: Event) -> Flow {
        let Event::Key(key) = input else {
            return Flow::Unchanged;
        };
        match key.code {
            KeyCode::Char('q') => Flow::Quit,
            KeyCode::Char('p') => panic!("a planned panic"),
            // A panic on another thread, then an exit that drops nothing:
            // only the panic hooks restore the terminal.
            KeyCode::Char('t') => {
                let thread = sb_cli_core::spawn::thread(std::thread::Builder::new(), || {
                    panic!("a thread's panic")
                });
                let _ = thread.expect("a thread").join();
                std::process::exit(3)
            }
            KeyCode::Char('s') => {
                let mut out = std::io::stdout();
                write!(out, "stuck").expect("write");
                out.flush().expect("flush");
                std::thread::sleep(Duration::from_secs(60));
                Flow::Unchanged
            }
            _ => {
                self.0 += 1;
                Flow::Redraw
            }
        }
    }

    fn draw(&mut self, frame: &mut Frame<'_>) {
        frame.render_widget(Paragraph::new(format!("keys {}", self.0)), frame.area());
    }
}

/// The child: a run log with cli-core's panic record, the signals thread,
/// then the screen on a current-thread runtime, as sb runs.
fn main() {
    let mode = std::env::var(CHILD).expect("the mode, in SB_TUI_CHILD");
    if mode == "baseline" {
        baseline();
        return;
    }
    let dir = std::env::var_os(LOG_DIR).expect("log dir");
    let (log, subscriber) = RunLog::open(Path::new(&dir)).expect("run log");
    tracing::subscriber::set_global_default(subscriber).expect("subscriber");
    log.record_panics();
    let shutdown = Shutdown::new();
    shutdown.listen_for_signals().expect("signals");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let on_tty = std::env::var_os(ON_TTY).is_some();
    let ending = runtime.block_on(async {
        let mut tui = if on_tty {
            let tty = std::fs::File::options()
                .read(true)
                .write(true)
                .open("/dev/tty")?;
            Tui::on_tty(&shutdown, tty)?
        } else {
            Tui::enter(&shutdown)?
        };
        let ending = tui.run(&mut Keys(0)).await;
        // `dropped`: the screen goes without `leave`, as on an early `?`.
        if mode == "dropped" {
            drop(tui);
        } else {
            tui.leave().await?;
        }
        ending
    });
    println!("ending {ending:?}");
    // As sb's main ends a run: by the signal after a SIGTERM.
    let _ = std::process::Termination::report(finish_run(
        &shutdown.snapshot(),
        None,
        None,
        &mut std::io::stderr(),
    ));
}

/// The harness's baseline: raw mode, then each byte read shows the count
/// at once.
fn baseline() {
    crossterm::terminal::enable_raw_mode().expect("raw mode");
    let mut out = std::io::stdout();
    let mut count = 0;
    write!(out, "\r\nkeys {count}").expect("write");
    out.flush().expect("flush");
    let mut byte = [0];
    while std::io::stdin().read(&mut byte).expect("read") == 1 && byte[0] != b'q' {
        count += 1;
        write!(out, "\r\nkeys {count}").expect("write");
        out.flush().expect("flush");
    }
    crossterm::terminal::disable_raw_mode().expect("cooked mode");
}
