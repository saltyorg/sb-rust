//! `stream` with a child that writes a coloured block over several lines
//! (term-ui spec, the output lines' colours), on a colour screen: what one
//! line of a pipe leaves on opens that pipe's next line, stdout and
//! stderr each their own, so the block shows as a terminal shows it. Its
//! own binary: the colour theme it installs is the process's.

use indicatif::InMemoryTerm;
use sb_cli_core::cancel::Shutdown;
use sb_cli_core::theme::{self, Palette, Profile, Theme};
use sb_exec::Cmd;
use sb_term_ui::{Labels, Options, Runner, Target};

/// The screen after `script`'s child, streamed in a step that fails with
/// it (so its lines stay in the finished tree), with colour on.
async fn screen_after(script: &'static str) -> vt100::Screen {
    theme::install(Theme::resolve(&Palette::default(), Profile::Ansi));
    let term = InMemoryTerm::new(40, 120);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: true,
        },
    };
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb test", &shutdown, None, options);
    let _ = run
        .step(Labels::new("Running", "ran"), async |step| {
            let _ = Cmd::new("sh")
                .arg("-c")
                .arg(script)
                .stream(step)
                .await?
                .check()?;
            Ok(())
        })
        .await;
    run.finish();
    let rows = std::num::NonZeroU16::new(40).expect("rows");
    let cols = std::num::NonZeroU16::new(120).expect("columns");
    let mut screen = vt100::Parser::new(rows, cols, 0);
    // Its rows end in a bare `\n`, which vt100 takes as a line feed only.
    let formatted = String::from_utf8_lossy(&term.contents_formatted()).replace('\n', "\r\n");
    screen.process(formatted.as_bytes());
    screen.screen().clone()
}

/// The background of the first character of the row that is `text`
/// past the guide lines (the command's row also holds it).
fn background(screen: &vt100::Screen, text: &str) -> vt100::Color {
    for row in 0..40 {
        let line = screen.contents_between(row, 0, row, 120);
        if line.trim() == text {
            let at = line.find(text).expect("on the row");
            let column = u16::try_from(line[..at].chars().count()).expect("a column");
            return screen.cell(row, column).expect("a cell").bgcolor();
        }
    }
    panic!("no {text:?} on {:?}", screen.contents());
}

const RED: vt100::Color = vt100::Color::Idx(1);

/// stdout's block: "two" stays red; the other pipe's line between them
/// takes nothing from it.
#[tokio::test]
async fn a_coloured_block_on_stdout_keeps_its_colour() {
    let screen = screen_after(
        "printf '\\033[41mone\\n'; sleep 0.1; printf 'plain\\n' >&2; sleep 0.1; \
         printf 'two\\033[0m\\n'; printf 'after\\n'; exit 1",
    )
    .await;
    assert_eq!(background(&screen, "one"), RED);
    assert_eq!(background(&screen, "two"), RED);
    assert_eq!(background(&screen, "plain"), vt100::Color::Default);
    assert_eq!(background(&screen, "after"), vt100::Color::Default);
}

/// stderr's block, the same.
#[tokio::test]
async fn a_coloured_block_on_stderr_keeps_its_colour() {
    let screen = screen_after(
        "printf '\\033[41mone\\n' >&2; sleep 0.1; printf 'plain\\n'; sleep 0.1; \
         printf 'two\\033[0m\\n' >&2; printf 'after\\n' >&2; exit 1",
    )
    .await;
    assert_eq!(background(&screen, "one"), RED);
    assert_eq!(background(&screen, "two"), RED);
    assert_eq!(background(&screen, "plain"), vt100::Color::Default);
    assert_eq!(background(&screen, "after"), vt100::Color::Default);
}
