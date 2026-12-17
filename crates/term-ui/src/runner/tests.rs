use super::*;
use indicatif::InMemoryTerm;

/// The handles' `Debug`: a step's id and label, a group's parent step
/// and how many siblings run; the runner shows nothing of its state.
#[tokio::test]
async fn the_handles_debug_names_the_step() {
    let shutdown = Shutdown::new();
    let options = Options {
        target: Target::InMemory {
            term: InMemoryTerm::new(10, 80),
            colour: false,
        },
    };
    let mut run = Runner::start("sb test", &shutdown, None, options);
    assert_eq!(format!("{run:?}"), "Runner { .. }");
    let shown = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut shown = vec![format!("{step:?}")];
            let group = step.group::<()>();
            shown.push(format!("{group:?}"));
            group.join().await?;
            let all = step.group_all::<()>();
            shown.push(format!("{all:?}"));
            assert!(all.join().await.is_empty());
            Ok(shown)
        })
        .await
        .expect("step");
    run.finish();
    assert!(shown[0].starts_with("Step { id: "), "{}", shown[0]);
    assert!(
        shown[0].ends_with(", name: \"Checking\", .. }"),
        "{}",
        shown[0]
    );
    for group in &shown[1..] {
        assert!(group.contains("Group { parent: Step { id: "), "{group}");
        assert!(group.contains("running: 0, .. }"), "{group}");
    }
    assert!(shown[2].starts_with("GroupAll(Group {"), "{}", shown[2]);
}

/// A line's `Debug` is its masked text: a `?line` field or a `dbg!`
/// can't print a secret.
#[test]
fn a_lines_debug_keeps_its_secret() {
    let line = Line::new("token ").secret("debug-secret-zz").text(" end");
    let shown = format!("{line:?}");
    assert!(!shown.contains("debug-secret-zz"), "{shown}");
    assert_eq!(
        shown,
        format!("Line {{ text: \"token {WITHHELD} end\", shown: false, .. }}")
    );
}

/// A runner whose live area is on a reflowing screen `width` wide
/// (`crate::reflow`), under `before`, which is already on it: the
/// in-memory screen's runner with its live area moved there, the
/// screen's width read at each redraw, as stderr's is.
fn on_reflowing(width: u16, before: &str) -> (crate::reflow::Screen, Runner) {
    let reflowing = crate::reflow::Screen::new(width);
    reflowing.write(before);
    let (_, options) = screen();
    let run = Runner::start("sb demo", &Shutdown::new(), None, options);
    {
        let mut state = lock(&run.shared);
        state.mode = Mode::Live(Area::new(live_target(reflowing.clone())));
        state.size = Size::Reflowing(reflowing.clone());
        state.redraw();
    }
    (reflowing, run)
}

/// The screen's rows, the spinner's frame masked.
fn shown(screen: &crate::reflow::Screen) -> Vec<String> {
    screen
        .rows()
        .into_iter()
        .map(|row| {
            row.chars()
                .map(|c| {
                    if ('\u{2800}'..='\u{28ff}').contains(&c) {
                        '*'
                    } else {
                        c
                    }
                })
                .collect()
        })
        .collect()
}

/// A step with a notice, the screen resized from `from` to `to`
/// columns, another notice; the screen mid-step and at the end. With
/// `from == to`, the same run on a screen of one width throughout.
async fn resized_run(from: u16, to: u16) -> (Vec<String>, Vec<String>) {
    let (reflowing, mut run) = on_reflowing(from, "before 1\nbefore 2\n");
    let mut during = Vec::new();
    run.step(
        Labels::new("Checking settings.yml", "settings.yml checked"),
        async |step| {
            step.info("first notice");
            reflowing.resize(to);
            step.info("second notice");
            during = shown(&reflowing);
            Ok(())
        },
    )
    .await
    .expect("step");
    run.finish();
    (during, shown(&reflowing))
}

/// Widened while it runs, the live area is drawn again in place at
/// the new width, as on a screen that wide from the start: the lines
/// above it are kept, and no row holds two of its lines (indicatif
/// pads each line to the width, so the next one starts by the
/// terminal's wrap; a reflowing terminal joined them when it widened).
#[tokio::test]
async fn a_widened_screen_gets_the_live_area_in_place() {
    let (during, end) = resized_run(60, 100).await;
    let (fresh_during, fresh_end) = resized_run(100, 100).await;
    assert_eq!(during, fresh_during);
    assert_eq!(end, fresh_end);
    assert_eq!(
        during[..3],
        ["before 1", "before 2", "sb demo"],
        "{during:#?}"
    );
}

/// Narrowed while it runs, past the width of its lines, the live
/// area is drawn again in place, as on a screen that narrow from the
/// start: the title and each step once. A reflowing terminal wraps
/// each line that no longer fits onto more rows, which the redraw
/// must move up over too.
#[tokio::test]
async fn a_narrowed_screen_shows_the_live_area_once() {
    let (during, end) = resized_run(100, 40).await;
    let (fresh_during, fresh_end) = resized_run(40, 40).await;
    assert_eq!(during, fresh_during);
    assert_eq!(end, fresh_end);
    assert_eq!(
        during[..3],
        ["before 1", "before 2", "sb demo"],
        "{during:#?}"
    );
}

fn screen() -> (InMemoryTerm, Options) {
    let term = InMemoryTerm::new(20, 100);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    (term, options)
}

/// On a terminal a step event's redraw waits for the next frame when
/// the area was drawn under a frame ago: a burst of events costs a
/// render a frame. A pause draws one that waited first, so what the
/// pause prints comes after it.
#[tokio::test(start_paused = true)]
async fn a_step_events_redraw_waits_for_the_next_frame() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    // As on a terminal (the in-memory screen draws every event).
    lock(&run.shared).throttle.on = true;
    run.step(Labels::new("Reading a", "a read"), async |step| {
        // The step's start drew; its notice comes within a frame.
        step.info("first notice");
        let shown = term.contents();
        assert!(shown.contains("Reading a"), "{shown}");
        assert!(!shown.contains("first notice"), "{shown}");
        tokio::time::sleep(FRAME).await;
        let shown = term.contents();
        assert!(shown.contains("first notice"), "the frame drew it: {shown}");
        // A frame on, an event draws at once.
        tokio::time::sleep(FRAME * 2).await;
        step.info("second notice");
        let shown = term.contents();
        assert!(shown.contains("second notice"), "{shown}");
        Ok(())
    })
    .await
    .expect("step");
    // The step's end came within a frame of the last draw: it waits,
    // and the pause draws it before anything printed during it.
    let shown = term.contents();
    assert!(!shown.contains("a read"), "{shown}");
    run.pause_over();
    let shown = term.contents();
    assert!(shown.contains("a read"), "drawn at the pause: {shown}");
    run.resume(false);
    run.finish();
}

/// A transient step that starts and ends within a frame of the last
/// draw shows running once: its end draws its waiting start first,
/// then waits. Any other step's end waits for the frame.
#[tokio::test(start_paused = true)]
async fn a_step_shorter_than_a_frame_shows_running_once() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    lock(&run.shared).throttle.on = true;
    // A first step drawn, so the next events come within a frame.
    run.step(Labels::new("Reading a", "a read"), async |_| Ok(()))
        .await
        .expect("step");
    let before = lock(&run.shared).throttle.renders;
    run.step(Labels::new("Reading b", "b read"), async |step| {
        step.info("b notice");
        Ok(())
    })
    .await
    .expect("step");
    assert_eq!(lock(&run.shared).throttle.renders, before, "it waits");
    run.step(
        Labels::new("Reading c", "c read").transient(),
        async |step| {
            let shown = term.contents();
            assert!(!shown.contains("Reading c"), "its start waits: {shown}");
            step.info("c notice");
            Ok(())
        },
    )
    .await
    .expect("step");
    let state = lock(&run.shared);
    // One render, at the end, of the step running, its notice in it;
    // the end itself waits for the frame.
    assert_eq!(state.throttle.renders, before + 1);
    assert!(state.throttle.pending);
    drop(state);
    let shown = term.contents();
    assert!(
        shown.contains("Reading c") && shown.contains("c notice") && !shown.contains("c read"),
        "{shown}"
    );
    run.finish();
    let shown = term.contents();
    assert!(
        shown.contains("b read") && !shown.contains("Reading c"),
        "{shown}"
    );
}

/// Two steps run one after another; at the end the screen holds the
/// finished tree and nothing of the live area.
#[tokio::test]
async fn a_run_ends_as_the_finished_tree() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let value = run
        .step(
            Labels::new("Reading accounts.yml", "accounts.yml read"),
            async |step| {
                step.info("3 accounts");
                Ok(3)
            },
        )
        .await;
    assert_eq!(value.ok(), Some(3));
    // The ending is drawn as soon as the body returns.
    assert!(
        term.contents().contains("✓ accounts.yml read"),
        "{}",
        term.contents()
    );
    run.step(
        Labels::new("Checking settings.yml", "settings.yml checked"),
        async |step| {
            step.warn("unknown key: downloads.extra");
            step.output("checking item 1 of 2");
            Ok(())
        },
    )
    .await
    .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ├── ✓ accounts.yml read                                       0.0s
    │   › 3 accounts
    ╰── ✓ settings.yml checked                                    0.0s
        ! unknown key: downloads.extra
    ");
}

/// A transient step (the maintainer, 2026-11-14) shows under the
/// run's title while it runs; once it succeeds, neither it nor the
/// title is left: a run of transient steps alone leaves nothing.
#[tokio::test]
async fn a_transient_step_leaves_nothing_once_done() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    let seen = run
        .step(
            Labels::new("Listing Saltbox_mod tags", "Saltbox_mod tags listed").transient(),
            async |step| {
                step.output("TASK TAGS: [always]");
                Ok(term.contents())
            },
        )
        .await
        .expect("step");
    assert!(seen.starts_with("sb list\n"), "{seen}");
    assert!(seen.contains("⠋ Listing Saltbox_mod tags"), "{seen}");
    run.finish();
    assert_eq!(term.contents().trim(), "", "{}", term.contents());
}

/// A transient step that fails stays, drawn as any failed step, with
/// the title it was held back with; one that succeeds after a kept
/// step leaves that step the last branch.
#[tokio::test]
async fn a_failed_transient_step_stays() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    let result: Result<(), Exit> = run
        .step(
            Labels::new("Listing Saltbox_mod tags", "listed").transient(),
            async |_| anyhow::bail!("ansible-playbook exited with code 4"),
        )
        .await;
    assert!(matches!(result, Err(Exit(1))));
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✗ Listing Saltbox_mod tags                                0.0s
        ansible-playbook exited with code 4
    ");

    let (term, options) = screen();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    run.step(Labels::new("Updating", "updated"), async |_| Ok(()))
        .await
        .expect("step");
    run.step(Labels::new("Listing", "listed").transient(), async |_| {
        Ok(())
    })
    .await
    .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✓ updated                                                 0.0s
    ");
}

/// A transient step before a kept one: the title is printed with the
/// kept step, and the transient step is gone.
#[tokio::test]
async fn a_kept_step_after_a_transient_one_prints_the_title() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    run.step(Labels::new("Listing", "listed").transient(), async |_| {
        Ok(())
    })
    .await
    .expect("step");
    run.step(Labels::new("Updating", "updated"), async |step| {
        step.step(Labels::new("Inner", "inner").transient(), async |_| Ok(()))
            .await?;
        Ok(())
    })
    .await
    .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✓ updated                                                 0.0s
    ");
}

/// A run with transient steps holds every finished step until it ends
/// (the maintainer, 2026-11-14): when one fails, the whole tree is
/// printed as a run without transient steps prints it, the steps that
/// succeeded included.
#[tokio::test]
async fn a_failure_keeps_the_whole_tree() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    run.step(
        Labels::new("Updating Saltbox", "Saltbox updated").transient(),
        async |step| {
            step.step(Labels::new("Inner", "inner done"), async |_| Ok(()))
                .await?;
            Ok(())
        },
    )
    .await
    .expect("step");
    let seen = term.contents();
    let result: Result<(), Exit> = run
        .step(
            Labels::new("Updating Sandbox", "Sandbox updated").transient(),
            async |_| anyhow::bail!("exit 4"),
        )
        .await;
    assert!(matches!(result, Err(Exit(1))));
    run.finish();
    // Held while the run went on: drawn live, not printed for good.
    assert!(seen.contains("✓ Saltbox updated"), "{seen}");
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ├── ✓ Saltbox updated                                         0.0s
    │   ╰── ✓ inner done                                          0.0s
    ╰── ✗ Updating Sandbox                                        0.0s
        exit 4
    ");
}

/// A failure caught under a transient step still counts: the run
/// keeps its whole tree, as for any step that failed (decision 12).
#[tokio::test]
async fn a_caught_failure_keeps_the_whole_tree() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    run.step(Labels::new("Listing", "listed").transient(), async |step| {
        let retry = Labels::new("First try", "first try done");
        let _ = step
            .step(retry, async |_| -> anyhow::Result<()> {
                anyhow::bail!("refused")
            })
            .await;
        Ok(())
    })
    .await
    .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✓ listed                                                  0.0s
        ╰── ✗ First try                                           0.0s
            refused
    ");
}

/// A transient step that Ctrl-C interrupts stays, with the title it was
/// held back with, as any interrupted step (decision 12).
#[tokio::test(start_paused = true)]
async fn an_interrupted_transient_step_stays() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    let signal = shutdown.clone();
    let result: Result<(), Exit> = run
        .step(Labels::new("Listing", "listed").transient(), async |step| {
            let token = step.token();
            let wait = tokio::time::sleep(Duration::from_secs(9));
            tokio::select! {
                () = wait => Ok(()),
                () = async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    signal.signalled(2);
                    token.cancelled().await;
                } => anyhow::bail!("cancelled"),
            }
        })
        .await;
    std::assert_matches!(result, Err(_));
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✗ Listing                                   interrupted · 0.0s
    ");
}

/// A transient step whose future is dropped (a timeout) ends stopped
/// and stays (decision 12).
#[tokio::test(start_paused = true)]
async fn a_stopped_transient_step_stays() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb list", &shutdown, None, options);
    let step = run.step(
        Labels::new("Listing", "listed").transient(),
        async |_| -> anyhow::Result<()> {
            tokio::time::sleep(Duration::from_secs(9)).await;
            Ok(())
        },
    );
    let timed_out = tokio::time::timeout(Duration::from_secs(1), step).await;
    std::assert_matches!(timed_out, Err(_));
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb list
    ╰── ✗ Listing                                       stopped · 0.0s
    ");
}

/// While a step runs, the live area shows it with its spinner, and its
/// output from the next frame on.
#[tokio::test(start_paused = true)]
async fn a_running_step_is_live() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let seen = run
        .step(
            Labels::new("Pulling images", "images pulled"),
            async |step| {
                step.output("pulling sonarr");
                tokio::time::sleep(FRAME).await;
                Ok(term.contents())
            },
        )
        .await
        .expect("step");
    insta::assert_snapshot!(seen, @r"
    sb demo
    ├── ⠙ Pulling images                                          0.0s
    │   pulling sonarr
    ");
    drop(run);
    assert!(
        term.contents()
            .ends_with("╰── ✓ images pulled                                           0.0s")
    );
}

/// A live tree taller than the screen keeps its running step and the
/// step's output in view: the oldest finished steps collapse to
/// "… N finished" (ui-M1, hardening plan decision 17).
#[tokio::test(start_paused = true)]
async fn a_tree_taller_than_the_screen_keeps_the_running_step() {
    let term = InMemoryTerm::new(12, 80);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let seen = run
        .step(
            Labels::new("Starting containers", "containers started"),
            async |step| {
                for i in 0..30 {
                    step.step(
                        Labels::new(format!("Starting app{i:02}"), format!("app{i:02} started")),
                        async |_| Ok(()),
                    )
                    .await?;
                }
                step.step(Labels::new("Starting plex", "plex started"), async |step| {
                    step.output("plex: waiting for its health check");
                    // A few frames, so one has drawn the output line
                    // whichever tick the paused clock lands on.
                    tokio::time::sleep(FRAME * 3).await;
                    Ok(term.contents())
                })
                .await
                .map_err(anyhow::Error::from)
            },
        )
        .await
        .expect("step");
    let lines: Vec<&str> = seen.lines().collect();
    assert_eq!(lines.len(), 12, "{seen}");
    // The title heads the live area until the run's end (decision 14).
    assert_eq!(lines[0], "sb demo", "{seen}");
    assert!(lines[1].contains("Starting containers"), "{seen}");
    assert_eq!(lines[2], "│   ├── … 23 finished", "{seen}");
    assert!(lines[3].contains("✓ app23 started"), "{seen}");
    assert!(lines[10].contains("Starting plex"), "{seen}");
    assert_eq!(lines[11], "│   │   plex: waiting for its health check");
    run.finish();
}

/// A body's error fails the step: ✗ with its failure label, and the
/// quiet `Exit(1)` comes back, so the command's `?` ends the run.
#[tokio::test]
async fn a_failing_body_fails_the_step_quietly() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let result: Result<(), Exit> = run
        .step(
            Labels::new("Pulling", "pulled").failure("pull failed"),
            async |_| anyhow::bail!("timeout"),
        )
        .await;
    assert!(matches!(result, Err(Exit(1))));
    run.finish();
    assert!(
        term.contents().contains("╰── ✗ pull failed"),
        "{}",
        term.contents()
    );
}

/// A failed child (exec's `Failed`), even behind context, fails the
/// step with how it ended in the time column and its last lines in the
/// block; the command then exits 1 (exec decision 5).
#[tokio::test]
async fn a_failed_child_shows_how_it_ended() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let result: Result<(), Exit> = run
        .step(Labels::new("Checking", "checked"), async |_| {
            let child = ChildFailure::new(
                "systemctl is-active [ARG] exited with code 3",
                "exit 3",
                vec!["inactive".into()],
            );
            Err(anyhow::Error::new(child).context("checking the controller"))
        })
        .await;
    assert!(matches!(result, Err(Exit(1))));
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✗ Checking                                       exit 3 · 0.0s
        checking the controller
        systemctl is-active [ARG] exited with code 3
        inactive
    ");
}

/// Only a failure shows a child's reason: a child failing because the
/// run was interrupted or stopped ends as those rows say, with no
/// reason and no block.
#[tokio::test]
async fn other_endings_win_over_a_failed_child() {
    for (how, why) in [
        ("signal", "interrupted · 0.0s"),
        ("request", "stopped · 0.0s"),
    ] {
        let (term, options) = screen();
        let shutdown = Shutdown::new();
        let mut run = Runner::start("sb demo", &shutdown, None, options);
        let _ = run
            .step(
                Labels::new("Checking", "checked"),
                async |_| -> anyhow::Result<()> {
                    let child =
                        ChildFailure::new("x exited with code 3", "exit 3", vec!["last".into()]);
                    if how == "signal" {
                        shutdown.signalled(2);
                    } else {
                        let _ = shutdown.request(0);
                    }
                    Err(child.into())
                },
            )
            .await;
        run.finish();
        let screen = term.contents();
        assert!(screen.contains(why), "{how}: {screen}");
        for hidden in ["exit 3", "x exited", "last"] {
            assert!(!screen.contains(hidden), "{how}: {hidden}: {screen}");
        }
    }
}

/// The failed child is found anywhere in the chain: behind a command's
/// own error type holding it as its source, not only behind context.
#[tokio::test]
async fn a_failed_child_is_found_below_another_error() {
    #[derive(Debug, thiserror::Error)]
    #[error("the controller service isn't running")]
    struct NotRunning(#[source] ChildFailure);
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(
            Labels::new("Checking", "checked"),
            async |_| -> anyhow::Result<()> {
                let child =
                    ChildFailure::new("x exited with code 3", "exit 3", vec!["inactive".into()]);
                Err(NotRunning(child).into())
            },
        )
        .await;
    run.finish();
    let screen = term.contents();
    assert!(screen.contains("exit 3 · 0.0s"), "{screen}");
    assert!(screen.contains("    inactive"), "{screen}");
}

/// A reason is cleaned like every line drawn: no control character
/// reaches the screen through it.
#[tokio::test]
async fn a_reason_is_cleaned_before_it_is_drawn() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(
            Labels::new("Checking", "checked"),
            async |_| -> anyhow::Result<()> {
                Err(ChildFailure::new("x failed", "exit\n\x1b[2J3", vec![]).into())
            },
        )
        .await;
    run.finish();
    let screen = term.contents();
    assert!(!screen.contains("\x1b[2J"), "{screen:?}");
    assert!(screen.contains("exit"), "{screen}");
}

/// An error that is already a quiet exit passes up unchanged, and the
/// step reads "sub-step failed".
#[tokio::test]
async fn a_quiet_exit_passes_up_unchanged() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let result: Result<(), Exit> = run
        .step(Labels::new("Checking", "checked"), async |_| {
            Err(Exit(7).into())
        })
        .await;
    assert!(matches!(result, Err(Exit(7))));
    run.finish();
    assert!(
        term.contents().contains("sub-step failed · 0.0s"),
        "{}",
        term.contents()
    );
}

/// Ctrl-C during a step: the step reads "interrupted"; after the
/// command's own request it reads "stopped".
#[tokio::test]
async fn cancelled_steps_say_why() {
    for (signal, why) in [(true, "interrupted · 0.0s"), (false, "stopped · 0.0s")] {
        let (term, options) = screen();
        let shutdown = Shutdown::new();
        let mut run = Runner::start("sb demo", &shutdown, None, options);
        let result: Result<(), Exit> = run
            .step(Labels::new("Waiting", "waited"), async |step| {
                if signal {
                    shutdown.signalled(2);
                } else {
                    let _ = shutdown.request(0);
                }
                assert!(step.token().is_cancelled());
                anyhow::bail!("cancelled")
            })
            .await;
        assert!(matches!(result, Err(Exit(1))));
        run.finish();
        assert!(term.contents().contains(why), "{}", term.contents());
    }
}

/// Once the run is cancelled, a step isn't drawn and its body doesn't
/// run.
#[tokio::test]
async fn no_step_starts_after_a_cancel() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = shutdown.request(0);
    let mut ran = false;
    let result = run
        .step(Labels::new("Late", "late"), async |_| {
            ran = true;
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(Exit(1))) && !ran);
    run.finish();
    assert_eq!(term.contents(), "sb demo");
}

/// A step whose future is dropped (a timeout) reads "stopped", and the
/// run goes on: the next step and the end still draw.
#[tokio::test(start_paused = true)]
async fn a_dropped_step_reads_stopped() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let slow = run.step(Labels::new("Slow", "slow done"), async |_| {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok(())
    });
    std::assert_matches!(
        tokio::time::timeout(Duration::from_millis(20), slow).await,
        Err(_)
    );
    run.step(Labels::new("Next", "next done"), async |_| Ok(()))
        .await
        .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ├── ✗ Slow                                          stopped · 0.0s
    ╰── ✓ next done                                               0.0s
    ");
}

/// A panicking body unwinds through the runner without a second panic
/// (which would abort): the panic arrives as itself.
#[tokio::test]
async fn a_panicking_body_unwinds_cleanly() {
    let (_term, options) = screen();
    let local = tokio::task::LocalSet::new();
    let joined = local
        .run_until(async move {
            tokio::task::spawn_local(async move {
                let shutdown = Shutdown::new();
                // (A panic shows no failure block: see the plain test.)
                let mut run = Runner::start("sb demo", &shutdown, None, options);
                let _ = run
                    .step(
                        Labels::new("Boom", "boom"),
                        async |_| -> anyhow::Result<()> { panic!("a broken body") },
                    )
                    .await;
            })
            .await
        })
        .await;
    std::assert_matches!(joined, Err(e) if e.is_panic());
}

/// The frame task moves the spinner while a step runs.
#[tokio::test(start_paused = true)]
async fn the_spinner_moves() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let (before, after) = run
        .step(Labels::new("Waiting", "waited"), async |_| {
            let before = term.contents();
            tokio::time::sleep(FRAME * 2).await;
            Ok((before, term.contents()))
        })
        .await
        .expect("step");
    let glyph = |screen: &str| screen.lines().nth(1).and_then(|l| l.chars().nth(4));
    assert_ne!(glyph(&before), glyph(&after), "{before}\n{after}");
    run.finish();
}

/// The live area never shrinks while running: a long tail followed by a
/// short step leaves no old line on screen (blank lines are drawn over
/// it), and an empty output line is drawn as a blank one.
#[tokio::test(start_paused = true)]
async fn the_live_area_never_shrinks() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.step(Labels::new("Long", "long done"), async |step| {
        for n in 0..6 {
            step.output(format!("tail line {n}"));
        }
        Ok(())
    })
    .await
    .expect("step");
    let during = run
        .step(Labels::new("Short", "short done"), async |step| {
            step.output("");
            tokio::time::sleep(FRAME).await;
            Ok(term.contents())
        })
        .await
        .expect("step");
    assert!(!during.contains("tail line"), "{during}");
    insta::assert_snapshot!(during, @r"
    sb demo
    ├── ✓ long done                                               0.0s
    ├── ⠙ Short                                                   0.0s
    │
    ");
    run.finish();
}

/// Every colour code a plain end line writes is of the profile's kind;
/// `ascii` writes none.
/// Each call's bytes, as the writer was handed them.
#[derive(Default)]
struct Writes(Vec<Vec<u8>>);

impl Write for Writes {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.push(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A plain line and its break go out in one write, a line that fits
/// the stack's buffer (up to 255 bytes) and a longer one alike.
#[test]
fn a_plain_line_is_one_write() {
    for line in [
        String::new(),
        "✓ Done   0.0s".to_string(),
        "x".repeat(255),
        "y".repeat(256),
        "z".repeat(4000),
    ] {
        let mut out = Writes::default();
        write_line(&mut out, &line).expect("written");
        assert_eq!(out.0, [format!("{line}\n").into_bytes()], "{}", line.len());
    }
}

#[test]
fn plain_end_lines_follow_the_profile() {
    use crate::style::sgr::{colour_codes, of_kind};
    use theme::{Palette, Profile, Theme};
    let labels = Labels::new("Pulling", "pulled");
    for profile in [
        Profile::TrueColor,
        Profile::Ansi256,
        Profile::Ansi,
        Profile::Ascii,
    ] {
        let theme = Theme::resolve(&Palette::default(), profile);
        let text: String = [Status::Done, Status::Failed, Status::Stopped]
            .into_iter()
            .map(|s| end_line(&theme, &labels, s, None, Duration::ZERO, true))
            .collect();
        let codes = colour_codes(&text);
        match profile {
            Profile::Ascii => assert!(!text.contains('\x1b'), "{text:?}"),
            _ => assert!(!codes.is_empty() && codes.iter().all(|c| of_kind(c, profile))),
        }
    }
}

/// Live, with colour on under the `ascii` theme (the tests' plain one):
/// a child's red reaches the screen as text, its code stripped.
#[tokio::test]
async fn ascii_strips_a_childs_codes_on_the_live_screen() {
    assert_eq!(theme::current().profile(), theme::Profile::Ascii);
    let term = InMemoryTerm::new(20, 100);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: true,
        },
    };
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(Labels::new("Running", "ran"), async |step| {
            step.info("\x1b[32mgreen note\x1b[0m");
            step.output("\x1b[31mchild red\x1b[0m");
            Err::<(), _>(anyhow::anyhow!("\x1b[31mred error\x1b[0m"))
        })
        .await;
    run.finish();
    let shown = String::from_utf8_lossy(&term.contents_formatted()).into_owned();
    assert!(term.contents().contains("red error"), "{shown:?}");
    assert!(term.contents().contains("child red"), "{shown:?}");
    assert!(term.contents().contains("green note"), "{shown:?}");
    assert!(
        crate::style::sgr::colour_codes(&shown).is_empty(),
        "{shown:?}"
    );
}

/// A line's own colour codes are kept only with colour on and a colour
/// profile; `ascii` strips them as colour off does.
#[test]
fn a_lines_own_codes_follow_colour_and_profile() {
    use theme::Profile;
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi] {
        assert!(keeps_codes(true, profile), "{profile:?}");
        assert!(!keeps_codes(false, profile), "{profile:?}");
    }
    assert!(!keeps_codes(true, Profile::Ascii));
    assert!(!keeps_codes(false, Profile::Ascii));
}

fn plain_theme() -> theme::Theme {
    theme::Theme::resolve(&theme::Palette::default(), theme::Profile::Ascii)
}

/// A line a child left in a colour (an SGR with no reset after it)
/// is closed at its end, so the colour doesn't run into the tree's
/// guide lines, the next row or the shell's prompt; a line that ends
/// reset, or holds no code, is kept as it is.
#[test]
fn a_line_left_in_a_colour_is_closed() {
    assert_eq!(lines("\x1b[7mreverse", true), ["\x1b[7mreverse\x1b[0m"]);
    assert_eq!(lines("\x1b[32mok\x1b[0m", true), ["\x1b[32mok\x1b[0m"]);
    assert_eq!(lines("\x1b[32mok\x1b[m", true), ["\x1b[32mok\x1b[m"]);
    assert_eq!(lines("plain", true), ["plain"]);
    assert_eq!(
        lines("\x1b[31mred\x1b[0m and", true),
        ["\x1b[31mred\x1b[0m and"]
    );
    assert_eq!(lines("\x1b[7mreverse", false), ["reverse"]);
    // A reset with a colour after it leaves the colour on.
    assert_eq!(lines("\x1b[0;31mred", true), ["\x1b[0;31mred\x1b[0m"]);
}

/// The codes a line leaves on, those after its last reset, open the
/// next line of the same text again, so a coloured block keeps its
/// colour on every line, as a terminal shows it, each line closed.
#[test]
fn a_colour_left_on_goes_on_to_the_next_line() {
    assert_eq!(
        lines("\x1b[41ma\nb\x1b[0m", true),
        ["\x1b[41ma\x1b[0m", "\x1b[41mb\x1b[0m"]
    );
    assert_eq!(
        lines("\x1b[1m\x1b[31ma\nb\nc\x1b[0m d\ne", true),
        [
            "\x1b[1m\x1b[31ma\x1b[0m",
            "\x1b[1m\x1b[31mb\x1b[0m",
            "\x1b[1m\x1b[31mc\x1b[0m d",
            "e"
        ]
    );
    assert_eq!(
        lines("\x1b[31ma\x1b[0m\x1b[4mb\nc", true),
        ["\x1b[31ma\x1b[0m\x1b[4mb\x1b[0m", "\x1b[4mc\x1b[0m"]
    );
    assert_eq!(
        lines("\x1b[0;31mred\nnext", true),
        ["\x1b[0;31mred\x1b[0m", "\x1b[31mnext\x1b[0m"]
    );
    assert_eq!(
        lines("\x1b[32mok\x1b[m\nnext", true),
        ["\x1b[32mok\x1b[m", "next"]
    );
    assert_eq!(lines("\x1b[41ma\nb", false), ["a", "b"]);
}

/// Every reset form ends a line's colour, any SGR whose parameters
/// are all zero or empty: a line that ends in one is kept as it is,
/// and opens nothing on the next.
#[test]
fn every_reset_form_ends_the_colour() {
    for reset in ["\x1b[00m", "\x1b[0;0m", "\x1b[;m", "\x1b[000m"] {
        let text = format!("\x1b[31mred{reset}\nnext");
        assert_eq!(
            lines(&text, true),
            [format!("\x1b[31mred{reset}"), "next".to_owned()],
            "{reset:?}"
        );
    }
}

/// The codes carried stay few: a reset-and-set starts them afresh, a
/// colour replaces the one before it, a code set again goes once, and
/// a partial close drops what it closes (or goes after a code that
/// sets several attributes at once).
#[test]
fn the_codes_carried_stay_few() {
    let text = "\x1b[0;31ma\n".repeat(50) + "end";
    let got = lines(&text, true);
    assert_eq!(got[1], "\x1b[31m\x1b[0;31ma\x1b[0m");
    assert_eq!(got[50], "\x1b[31mend\x1b[0m");
    assert_eq!(lines("\x1b[31ma\x1b[32mb\nc", true)[1], "\x1b[32mc\x1b[0m");
    assert_eq!(
        lines("\x1b[38;5;196ma\x1b[38;2;1;2;3mb\nc", true)[1],
        "\x1b[38;2;1;2;3mc\x1b[0m"
    );
    assert_eq!(
        lines("\x1b[1;31ma\x1b[1;31mb\nc", true)[1],
        "\x1b[1m\x1b[31mc\x1b[0m"
    );
    assert_eq!(
        lines("\x1b[1m\x1b[31ma\x1b[39mb\nc", true),
        ["\x1b[1m\x1b[31ma\x1b[39mb\x1b[0m", "\x1b[1mc\x1b[0m"]
    );
    assert_eq!(
        lines("\x1b[41ma\x1b[49m\nb", true),
        ["\x1b[41ma\x1b[49m", "b"]
    );
    assert_eq!(
        lines("\x1b[2m\x1b[1ma\x1b[22m\nb", true),
        ["\x1b[2m\x1b[1ma\x1b[22m", "b"]
    );
    assert_eq!(lines("\x1b[1;31ma\x1b[22m\nb", true)[1], "\x1b[31mb\x1b[0m");
}

/// A failure's lines: each error of the chain on its own, the child's
/// last lines carrying a colour from one to the next.
#[test]
fn a_failures_child_lines_carry_their_colour() {
    let chain = ["\x1b[31mfailed".to_owned(), "cause".to_owned()];
    let child = [
        "\x1b[41mone".to_owned(),
        "two\x1b[0m".to_owned(),
        "three".to_owned(),
    ];
    assert_eq!(
        failure_lines(&chain, &child, true),
        [
            "\x1b[31mfailed\x1b[0m",
            "cause",
            "\x1b[41mone\x1b[0m",
            "\x1b[41mtwo\x1b[0m",
            "three"
        ]
    );
    assert_eq!(
        failure_lines(&chain, &child, false),
        ["failed", "cause", "one", "two", "three"]
    );
}

/// Output text becomes lines: split at `\n`, only what follows the
/// last `\r` kept (progress output), escape codes stripped with colour
/// off.
#[test]
fn output_text_becomes_lines() {
    assert_eq!(lines("a\nb", true), ["a", "b"]);
    assert_eq!(lines("a\r\nb\r\n", true), ["a", "b"]);
    assert_eq!(lines("a\n", true), ["a"]);
    assert_eq!(lines("10%\r50%\r100%", true), ["100%"]);
    assert_eq!(lines("10%\r50%\r", true), ["50%"]);
    assert_eq!(lines("\x1b[32mok\x1b[0m", false), ["ok"]);
    assert_eq!(lines("\x1b[32mok\x1b[0m", true), ["\x1b[32mok\x1b[0m"]);
    assert_eq!(lines("", true), [""]);
    // Tabs to the next 8-column stop; other controls and escapes that
    // move the cursor are dropped, so widths are what the screen shows.
    assert_eq!(lines("ab\tc", true), ["ab      c"]);
    assert_eq!(lines("a\tb\tc", true), ["a       b       c"]);
    assert_eq!(
        lines("\x1b[31mab\x1b[0m\tc", true),
        ["\x1b[31mab\x1b[0m      c"]
    );
    assert_eq!(lines("a\x07b\x1b[K\x1b[1A", true), ["ab"]);
}

/// Output lines go through `DisplayText`: string sequences go with
/// their payloads, 8-bit forms included, colour on or off.
#[test]
fn output_lines_drop_strings_with_their_payloads() {
    for codes in [true, false] {
        assert_eq!(lines("a\x1b_payload\x1b\\b", codes), ["ab"]);
        assert_eq!(lines("a\x1b]0;title\x07b", codes), ["ab"]);
        assert_eq!(lines("a\u{9d}52;c;eA==\x07b", codes), ["ab"]);
        assert_eq!(lines("a\u{9b}2Jb", codes), ["ab"]);
        assert_eq!(lines("a\x1b[?1mb", codes), ["ab"]);
    }
    assert_eq!(lines("a\u{9b}31mb", true), ["a\x1b[31mb\x1b[0m"]);
}

/// Output reaches the live area on the next frame, not per line.
#[tokio::test(start_paused = true)]
async fn output_waits_for_the_next_frame() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let (before, after) = run
        .step(Labels::new("Pulling", "pulled"), async |step| {
            tokio::task::yield_now().await;
            step.output("layer 1");
            let before = term.contents();
            // Past the next tick (a tick sharing this sleep's deadline may
            // run after it).
            tokio::time::sleep(FRAME * 2).await;
            Ok((before, term.contents()))
        })
        .await
        .expect("step");
    assert!(
        !before.contains("layer 1") && after.contains("layer 1"),
        "{before}\n{after}"
    );
    run.finish();
}

/// Secret values are replaced in place on screen too (maintainer,
/// decision 8, amended), unless the command opts in with `shown` (the
/// in-memory screen counts as a terminal).
#[tokio::test(start_paused = true)]
async fn sensitive_text_is_withheld_on_screen_unless_shown() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let live = run
        .step(Labels::new("Checking", "checked"), async |step| {
            step.warn(
                Line::new("bad token ")
                    .secret("hidden-secret-1")
                    .text(" in settings.yml"),
            );
            step.info(Line::new("password: ").secret("shown-to-the-user").shown());
            step.output(Line::sensitive("hidden-secret-2"));
            step.output(Line::sensitive("shown-output").shown());
            // Past the next frame, so the output tail is on screen.
            tokio::time::sleep(FRAME * 2).await;
            Ok(term.contents())
        })
        .await
        .expect("step");
    run.finish();
    assert!(!live.contains("hidden-secret"), "{live}");
    // Only the value is replaced, in its place.
    assert!(
        live.contains("! bad token [REDACTED] in settings.yml"),
        "{live}"
    );
    assert!(live.contains("│   [REDACTED]"), "{live}");
    assert!(live.contains("› password: shown-to-the-user"), "{live}");
    assert!(live.contains("│   shown-output"), "{live}");
    assert!(!term.contents().contains("hidden-secret"));
}

/// Off a terminal, shown sensitive text is withheld too: stderr there
/// is a log. `shown` on a plain line changes nothing.
#[test]
fn shown_text_needs_a_terminal() {
    let shown = Line::sensitive("s").shown();
    assert_eq!(shown.on_screen(false, true), ["s"]);
    assert_eq!(shown.on_screen(false, false), [WITHHELD]);
    assert_eq!(Line::from("p").shown().on_screen(false, false), ["p"]);
    let owned = String::from("o");
    assert_eq!(Line::from(&owned).on_screen(false, false), ["o"]);
    assert_eq!(Line::from(owned).on_screen(false, false), ["o"]);
    let mixed = Line::new("token: ").secret("s").text(" (24 characters)");
    assert_eq!(
        mixed.on_screen(false, false),
        ["token: [REDACTED] (24 characters)"]
    );
}

/// A failure whose cause is sensitive shows the placeholder, never the
/// secret (decision 8), even behind anyhow's context.
#[tokio::test]
async fn a_sensitive_cause_is_withheld_in_the_failure_block() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(
            Labels::new("Checking", "checked"),
            async |_| -> anyhow::Result<()> {
                let secret =
                    sb_cli_core::log::Sensitive::new(std::io::Error::other("token=hunter2"));
                Err(anyhow::Error::new(secret).context("the token was refused"))
            },
        )
        .await;
    run.finish();
    let screen = term.contents();
    assert!(!screen.contains("hunter2"), "{screen}");
    assert!(
        screen.contains("    the token was refused\n    [REDACTED]"),
        "{screen}"
    );
}

/// A sub-step is a deeper branch; its parent ends after it.
#[tokio::test]
async fn sub_steps_nest_under_their_parent() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.step(Labels::new("Checking", "checked"), async |step| {
        step.step(Labels::new("Reading", "read"), async |_| Ok(()))
            .await?;
        step.step(Labels::new("Parsing", "parsed"), async |_| Ok(()))
            .await?;
        Ok(())
    })
    .await
    .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✓ checked                                                 0.0s
        ├── ✓ read                                                0.0s
        ╰── ✓ parsed                                              0.0s
    ");
}

/// Concurrent siblings run in a group; their results come back in
/// spawn order, whatever order they finish in.
#[tokio::test(start_paused = true)]
async fn a_group_returns_results_in_spawn_order() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let results = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group();
            group.spawn(Labels::new("Slow", "slow done"), |_| async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                Ok(1)
            });
            group.spawn(Labels::new("Fast", "fast done"), |_| async { Ok(2) });
            Ok(group.join().await?)
        })
        .await
        .expect("step");
    assert_eq!(results, [1, 2]);
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✓ checked                                                 0.0s
        ├── ✓ slow done                                           0.0s
        ╰── ✓ fast done                                           0.0s
    ");
}

/// A failing sibling stops the others ("stopped"), its parent reads
/// "sub-step failed", and its `Exit` comes back (decision 7).
#[tokio::test(start_paused = true)]
async fn a_failing_sibling_stops_the_others() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let result: Result<(), Exit> = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group();
            group.spawn(Labels::new("Waiting", "waited"), |step| async move {
                let token = step.token();
                match token
                    .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                    .await
                {
                    Some(()) => Ok(()),
                    None => anyhow::bail!("cancelled"),
                }
            });
            group.spawn(
                Labels::new("Failing", "never").failure("failed"),
                |_| async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    anyhow::bail!("refused")
                },
            );
            group.join().await?;
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(Exit(1))));
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✗ Checking                              sub-step failed · 0.0s
        ├── ✗ Waiting                                   stopped · 0.0s
        ╰── ✗ failed                                              0.0s
            refused
    ");
}

/// Ctrl-C with two siblings running marks both and their parent
/// interrupted (decision 7).
#[tokio::test(start_paused = true)]
async fn ctrl_c_interrupts_every_running_step() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let signal = shutdown.clone();
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group::<()>();
            for name in ["A", "B"] {
                group.spawn(Labels::new(name, "done"), |step| async move {
                    let token = step.token();
                    match token
                        .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                        .await
                    {
                        Some(()) => Ok(()),
                        None => anyhow::bail!("cancelled"),
                    }
                });
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            signal.signalled(2);
            group.join().await?;
            Ok(())
        })
        .await;
    run.finish();
    let screen = term.contents();
    // (Times read 0.0s: the in-memory screen's clock stands still.)
    assert_eq!(screen.matches("interrupted · 0.0s").count(), 3, "{screen}");
}

/// A group dropped without `join` (a `?` before it) stops its steps at
/// once, even one never run, and nothing is drawn after the run ends.
#[tokio::test(start_paused = true)]
async fn a_dropped_group_stops_its_steps_at_once() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(
            Labels::new("Checking", "checked"),
            async |step| -> anyhow::Result<()> {
                let mut group = step.group::<()>();
                group.spawn(Labels::new("Waiting", "waited"), |_| async {
                    tokio::time::sleep(Duration::from_secs(9)).await;
                    Ok(())
                });
                drop(group);
                anyhow::bail!("gave up")
            },
        )
        .await;
    run.finish();
    let at_end = term.contents();
    insta::assert_snapshot!(at_end, @r"
    sb demo
    ╰── ✗ Checking                                                0.0s
        gave up
        ╰── ✗ Waiting                                   stopped · 0.0s
    ");
    // The aborted task's late drop draws nothing more.
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(term.contents(), at_end);
}

/// A failing sibling stops the others at once, not when `join` is
/// finally polled (errgroup's stop).
#[tokio::test(start_paused = true)]
async fn a_failure_stops_its_siblings_at_once() {
    let (_term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let start = tokio::time::Instant::now();
    let stopped_after = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&stopped_after);
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group::<()>();
            group.spawn(Labels::new("Waiting", "waited"), move |step| async move {
                step.token().cancelled().await;
                *seen.lock().expect("lock") = Some(start.elapsed());
                anyhow::bail!("stopped")
            });
            group.spawn(Labels::new("Failing", "never"), |_| async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                anyhow::bail!("refused")
            });
            // The parent is busy before it joins.
            tokio::time::sleep(Duration::from_secs(5)).await;
            group.join().await?;
            Ok(())
        })
        .await;
    run.finish();
    let after = stopped_after.lock().expect("lock").expect("stopped");
    assert!(after < Duration::from_secs(2), "stopped after {after:?}");
}

/// A sibling that keeps its `Step` past its end (a detached task) draws
/// nothing more, and its sub-steps and groups don't start: tried while
/// another sibling still runs, so the group's token isn't cancelled
/// yet and only the step's own end decides.
#[tokio::test(start_paused = true)]
async fn a_detached_step_draws_nothing() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let observed = term.clone();
    run.step(Labels::new("Checking", "checked"), async |step| {
        let (kept_tx, kept_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let mut group = step.group();
        group.spawn(Labels::new("Leaking", "leaked"), move |step| async move {
            let _ = kept_tx.send(step);
            Ok(())
        });
        group.spawn(Labels::new("Holding", "held"), move |_| async move {
            let _ = release_rx.await;
            Ok(())
        });
        let mut kept = kept_rx.await.expect("the kept step");
        tokio::time::sleep(FRAME * 2).await;
        let before = observed.contents();
        kept.output("too late");
        kept.warn("too late");
        let late = kept
            .step(Labels::new("Late", "late"), async |_| Ok(()))
            .await;
        assert!(matches!(late, Err(Exit(1))));
        let mut inner = kept.group::<()>();
        inner.spawn(Labels::new("Late", "late"), |_| async { Ok(()) });
        assert!(matches!(inner.join().await, Err(Exit(1))));
        tokio::time::sleep(FRAME * 2).await;
        // The same screen, the spinner's frame aside.
        let still = |screen: String| -> String {
            screen
                .chars()
                .filter(|c| !('\u{2800}'..='\u{28FF}').contains(c))
                .collect()
        };
        assert_eq!(still(observed.contents()), still(before));
        let _ = release_tx.send(());
        group.join().await?;
        Ok(())
    })
    .await
    .expect("step");
    run.finish();
    assert!(!term.contents().contains("too late") && !term.contents().contains("Late"));
}

/// A panicking sibling stops the others at once too, not when `join`
/// is polled.
#[tokio::test(start_paused = true)]
async fn a_panic_stops_its_siblings_at_once() {
    let (_term, options) = screen();
    let start = tokio::time::Instant::now();
    let stopped_after = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&stopped_after);
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let joined = tokio::spawn(async move {
        let _ = run
            .step(Labels::new("Checking", "checked"), async |step| {
                let mut group = step.group::<()>();
                group.spawn(Labels::new("Waiting", "waited"), move |step| async move {
                    step.token().cancelled().await;
                    *seen.lock().expect("lock") = Some(start.elapsed());
                    anyhow::bail!("stopped")
                });
                group.spawn(Labels::new("Boom", "boom"), |_| async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    panic!("a broken sibling")
                });
                tokio::time::sleep(Duration::from_secs(5)).await;
                group.join().await?;
                Ok(())
            })
            .await;
    })
    .await;
    std::assert_matches!(joined, Err(e) if e.is_panic());
    let after = stopped_after.lock().expect("lock").expect("stopped");
    assert!(after < Duration::from_secs(2), "stopped after {after:?}");
}

/// A parent that panics with a group not joined: its open siblings are
/// dropped while the panic unwinds, and read ✗ (the endings table puts
/// that row first).
#[tokio::test(start_paused = true)]
async fn siblings_dropped_by_a_panic_read_failed() {
    let (_term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let shared = Arc::clone(&run.shared);
    let joined = tokio::spawn(async move {
        let _ = run
            .step(
                Labels::new("Checking", "checked"),
                async |step| -> anyhow::Result<()> {
                    let mut group = step.group::<()>();
                    group.spawn(Labels::new("Waiting", "waited"), |_| async {
                        tokio::time::sleep(Duration::from_secs(9)).await;
                        Ok(())
                    });
                    panic!("the parent broke")
                },
            )
            .await;
    })
    .await;
    std::assert_matches!(joined, Err(e) if e.is_panic());
    assert_eq!(
        lock(&shared).tree.statuses(),
        [Status::Failed, Status::Failed]
    );
}

/// A sub-step inside a stopped sibling reads "stopped" too: one failure
/// block, the failing sibling's.
#[tokio::test(start_paused = true)]
async fn a_sub_step_of_a_stopped_sibling_reads_stopped() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group::<()>();
            group.spawn(Labels::new("Outer", "outer done"), |mut step| async move {
                let inner = Labels::new("Inner", "inner done");
                step.step(inner, async |step| {
                    step.token().cancelled().await;
                    anyhow::bail!("cancelled")
                })
                .await?;
                Ok(())
            });
            group.spawn(Labels::new("Failing", "never"), |_| async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                anyhow::bail!("refused")
            });
            group.join().await?;
            Ok(())
        })
        .await;
    run.finish();
    let screen = term.contents();
    assert!(
        screen.contains("✗ Inner") && !screen.contains("cancelled"),
        "{screen}"
    );
    assert_eq!(screen.matches("stopped · 0.0s").count(), 2, "{screen}");
    assert_eq!(screen.matches("refused").count(), 1, "{screen}");
}

/// A failed sibling's kept `Step` adds no line to its drawn tail.
#[tokio::test(start_paused = true)]
async fn a_failed_siblings_kept_step_adds_no_lines() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let (kept_tx, kept_rx) = tokio::sync::oneshot::channel();
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group::<()>();
            group.spawn(
                Labels::new("Leaking", "leaked"),
                move |mut step| async move {
                    step.output("a last line");
                    let _ = kept_tx.send(step);
                    anyhow::bail!("refused")
                },
            );
            group.join().await?;
            Ok(())
        })
        .await;
    let mut kept = kept_rx.await.expect("the kept step");
    kept.output("too late");
    run.finish();
    let screen = term.contents();
    assert!(
        screen.contains("a last line") && !screen.contains("too late"),
        "{screen}"
    );
}

/// The command's own request during a group: siblings and parent read
/// "stopped", not interrupted.
#[tokio::test(start_paused = true)]
async fn a_request_stops_a_group() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let request = shutdown.clone();
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group::<()>();
            group.spawn(Labels::new("Waiting", "waited"), |step| async move {
                step.token().cancelled().await;
                anyhow::bail!("stopped")
            });
            tokio::task::yield_now().await;
            let _ = request.request(0);
            group.join().await?;
            Ok(())
        })
        .await;
    run.finish();
    let screen = term.contents();
    assert_eq!(screen.matches("stopped · 0.0s").count(), 2, "{screen}");
    assert!(!screen.contains("interrupted"), "{screen}");
}

/// A panicking sibling: the others are stopped, then the panic goes on.
#[tokio::test(start_paused = true)]
async fn a_panicking_sibling_resumes_its_panic() {
    let (_term, options) = screen();
    let waited = Arc::new(Mutex::new(false));
    let ended = Arc::clone(&waited);
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    // Read the tree itself: the in-memory screen drops draws closer
    // than its refresh rate allows, and nothing forces one after a panic.
    let shared = Arc::clone(&run.shared);
    let joined = tokio::spawn(async move {
        let _ = run
            .step(Labels::new("Checking", "checked"), async |step| {
                let mut group = step.group::<()>();
                group.spawn(Labels::new("Waiting", "waited"), move |step| async move {
                    step.token().cancelled().await;
                    *ended.lock().expect("lock") = true;
                    anyhow::bail!("stopped")
                });
                group.spawn(Labels::new("Boom", "boom"), |_| async {
                    tokio::task::yield_now().await;
                    panic!("a broken sibling")
                });
                group.join().await?;
                Ok(())
            })
            .await;
    })
    .await;
    let panic = joined.expect_err("the panic").into_panic();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"a broken sibling"));
    // The other was stopped (at once) and waited for; the panicking one
    // and their parent read ✗.
    assert!(
        *waited.lock().expect("lock"),
        "the other sibling wasn't waited for"
    );
    let statuses = lock(&shared).tree.statuses();
    assert_eq!(statuses, [Status::Failed, Status::Stopped, Status::Failed]);
}

/// A group that lets every sibling finish (config decision 3): a
/// failure stops no one, every ending is drawn, and every result comes
/// back in spawn order; the parent reads "sub-step failed".
#[tokio::test(start_paused = true)]
async fn a_group_all_lets_every_sibling_finish() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let mut seen = Vec::new();
    let result: Result<(), Exit> = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group_all();
            group.spawn(
                Labels::new("Failing", "never").failure("failed"),
                |_| async { anyhow::bail!("refused") },
            );
            group.spawn(Labels::new("Waiting", "waited"), |step| async move {
                let token = step.token();
                match token
                    .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                    .await
                {
                    Some(()) => Ok(2),
                    None => anyhow::bail!("cancelled"),
                }
            });
            group.spawn(Labels::new("Quick", "quick"), |_| async { Ok(3) });
            let results = group.join().await;
            seen = results.iter().map(|r| r.as_ref().ok().copied()).collect();
            for result in results {
                result?;
            }
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(Exit(1))));
    assert_eq!(seen, [None, Some(2), Some(3)]);
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✗ Checking                              sub-step failed · 0.0s
        ├── ✗ failed                                              0.0s
        │   refused
        ├── ✓ waited                                              0.0s
        ╰── ✓ quick                                               0.0s
    ");
}

/// A group that lets every sibling finish, inside a stopping group's
/// sibling: a failure in the outer group stops its steps, which read
/// "stopped" (the endings table, at any depth).
#[tokio::test(start_paused = true)]
async fn a_group_all_under_a_failed_sibling_reads_stopped() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let shared = Arc::clone(&run.shared);
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut outer = step.group::<()>();
            outer.spawn(Labels::new("Inner", "inner done"), |mut step| async move {
                let mut inner = step.group_all::<()>();
                inner.spawn(Labels::new("Leaf", "leaf done"), |step| async move {
                    let token = step.token();
                    match token
                        .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                        .await
                    {
                        Some(()) => Ok(()),
                        None => anyhow::bail!("cancelled"),
                    }
                });
                for result in inner.join().await {
                    result?;
                }
                Ok(())
            });
            outer.spawn(
                Labels::new("Bad", "never").failure("bad failed"),
                |_| async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    anyhow::bail!("refused")
                },
            );
            outer.join().await?;
            Ok(())
        })
        .await;
    run.finish();
    // Leaf sits under Inner on screen (tree order), though Inner's task
    // created it after Bad.
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ╰── ✗ Checking                              sub-step failed · 0.0s
        ├── ✗ Inner                                     stopped · 0.0s
        │   ╰── ✗ Leaf                                  stopped · 0.0s
        ╰── ✗ bad failed                                          0.0s
            refused
    ");
    // The statuses, in start order (Checking, Inner, Bad, Leaf).
    let statuses = lock(&shared).tree.statuses();
    assert_eq!(
        statuses,
        [
            Status::SubStepFailed,
            Status::Stopped,
            Status::Failed,
            Status::Stopped
        ]
    );
}

/// In a group that lets every sibling finish, a panic stops no one:
/// the others finish, then the panic resumes (the endings table).
#[tokio::test(start_paused = true)]
async fn a_group_all_panic_waits_for_the_others() {
    let (_term, options) = screen();
    let finished = Arc::new(Mutex::new(false));
    let ended = Arc::clone(&finished);
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let shared = Arc::clone(&run.shared);
    let joined = tokio::spawn(async move {
        let _ = run
            .step(Labels::new("Checking", "checked"), async |step| {
                let mut group = step.group_all::<()>();
                group.spawn(Labels::new("Waiting", "waited"), move |step| async move {
                    let token = step.token();
                    match token
                        .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                        .await
                    {
                        Some(()) => {
                            *ended.lock().expect("lock") = true;
                            Ok(())
                        }
                        None => anyhow::bail!("cancelled"),
                    }
                });
                group.spawn(Labels::new("Boom", "boom"), |_| async {
                    tokio::task::yield_now().await;
                    panic!("a broken sibling")
                });
                for result in group.join().await {
                    result?;
                }
                Ok(())
            })
            .await;
    })
    .await;
    let panic = joined.expect_err("the panic").into_panic();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"a broken sibling"));
    assert!(
        *finished.lock().expect("lock"),
        "the other sibling was stopped"
    );
    let statuses = lock(&shared).tree.statuses();
    assert_eq!(statuses, [Status::Failed, Status::Done, Status::Failed]);
}

/// Ctrl-C still interrupts every sibling of a group that lets them
/// all finish, and their parent.
#[tokio::test(start_paused = true)]
async fn ctrl_c_interrupts_a_group_all() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    let signal = shutdown.clone();
    let _ = run
        .step(Labels::new("Checking", "checked"), async |step| {
            let mut group = step.group_all::<()>();
            for name in ["A", "B"] {
                group.spawn(Labels::new(name, "done"), |step| async move {
                    let token = step.token();
                    match token
                        .run_until_cancelled(tokio::time::sleep(Duration::from_secs(9)))
                        .await
                    {
                        Some(()) => Ok(()),
                        None => anyhow::bail!("cancelled"),
                    }
                });
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            signal.signalled(2);
            for result in group.join().await {
                result?;
            }
            Ok(())
        })
        .await;
    run.finish();
    let screen = term.contents();
    assert_eq!(screen.matches("interrupted · 0.0s").count(), 3, "{screen}");
}

/// Each ending's word in the run log.
#[test]
fn outcomes_name_every_ending() {
    let names = [
        (Status::Done, "done"),
        (Status::Failed, "failed"),
        (Status::Interrupted, "interrupted"),
        (Status::Stopped, "stopped"),
        (Status::SubStepFailed, "sub-step failed"),
        (Status::Running, "running"),
    ];
    for (status, name) in names {
        assert_eq!(outcome(status), name);
    }
}

/// Plain end lines: ✓ with the done label and time, ✗ with why; the
/// time, and an ending's reason, three spaces after the label, as the
/// live tree separates them (the maintainer, 2026-11-04).
#[test]
fn plain_end_lines_say_how_a_step_ended() {
    let labels = Labels::new("Pulling", "pulled").failure("pull failed");
    let two = Duration::from_secs(2);
    assert_eq!(
        end_line(&plain_theme(), &labels, Status::Done, None, two, false),
        "✓ pulled   2.0s"
    );
    assert_eq!(
        end_line(&plain_theme(), &labels, Status::Failed, None, two, false),
        "✗ pull failed   2.0s"
    );
    assert_eq!(
        end_line(
            &plain_theme(),
            &labels,
            Status::Interrupted,
            None,
            two,
            false
        ),
        "✗ Pulling   interrupted · 2.0s"
    );
    assert_eq!(
        end_line(&plain_theme(), &labels, Status::Stopped, None, two, false),
        "✗ Pulling   stopped · 2.0s"
    );
    assert_eq!(
        end_line(
            &plain_theme(),
            &labels,
            Status::SubStepFailed,
            None,
            two,
            false
        ),
        "✗ Pulling   sub-step failed · 2.0s"
    );
    // A failed child's reason, as in the live tree.
    assert_eq!(
        end_line(
            &plain_theme(),
            &labels,
            Status::Failed,
            Some("SIGTERM"),
            two,
            false
        ),
        "✗ pull failed   SIGTERM · 2.0s"
    );
}

/// One tree for a run that pauses (decision 14): over, the live area
/// stays as drawn and nothing is printed; the runner isn't live, so
/// a prompt may ask; the next step draws on, and at the end the title
/// and every step are printed once, in one column, the answer a
/// notice under the step it followed.
#[tokio::test]
async fn a_paused_run_is_one_tree_printed_at_its_end() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.step(
        Labels::new("Checking for updates", "Checked for updates"),
        async |_| Ok(()),
    )
    .await
    .expect("step");
    let before = term.contents();
    run.pause_over();
    assert!(run.live.is_none(), "not live while paused");
    std::assert_matches!(run.frames, None);
    run.info("Saltbox: Kept branch 'develop' (your answer)");
    // Nothing drawn or printed while paused.
    assert_eq!(term.contents(), before);
    run.step(
        Labels::new(
            "Updating a checkout with a much longer label than the rest",
            "Checkout with a much longer label than the rest updated",
        ),
        async |_| Ok(()),
    )
    .await
    .expect("step");
    assert!(run.live.is_some(), "live again");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    sb demo
    ├── ✓ Checked for updates                                          0.0s
    │   › Saltbox: Kept branch 'develop' (your answer)
    ╰── ✓ Checkout with a much longer label than the rest updated      0.0s
    ");
}

/// Paused below: the live area is cleared, what the command writes
/// meanwhile stays above, and the tree is printed under it at the
/// end, once; a run that ends while paused below still prints it.
#[tokio::test]
async fn paused_below_the_tree_is_drawn_under_what_was_written() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.step(Labels::new("Reading", "Read"), async |_| Ok(()))
        .await
        .expect("step");
    run.pause_below();
    // Twice is once.
    run.pause_below();
    run.pause_over();
    run.warn("Skipped migrations: Saltbox x");
    indicatif::TermLike::write_line(&term, "a playbook's line").expect("write");
    run.step(Labels::new("Validating", "Validated"), async |_| Ok(()))
        .await
        .expect("step");
    run.pause_below();
    indicatif::TermLike::write_line(&term, "another line").expect("write");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    a playbook's line
    another line
    sb demo
    ├── ✓ Read                                                    0.0s
    │   ! Skipped migrations: Saltbox x
    ╰── ✓ Validated                                               0.0s
    ");
}

/// A notice before any step has nowhere to go but the run log.
#[tokio::test]
async fn a_notice_before_any_step_only_reaches_the_log() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.info("nothing to hang it under");
    run.finish();
    assert!(!term.contents().contains("nothing"), "{}", term.contents());
}

/// `update`'s path for migrations it runs: paused over for the
/// question, its answer noted, then paused below for the playbooks:
/// the area drawn before the question is cleared, the playbooks'
/// lines stay above, and the tree is printed once under them.
#[tokio::test]
async fn paused_over_then_below_prints_the_tree_under_what_was_written() {
    let (term, options) = screen();
    let shutdown = Shutdown::new();
    let mut run = Runner::start("sb demo", &shutdown, None, options);
    run.step(
        Labels::new(
            "Checking for new announcements",
            "Checked for new announcements",
        ),
        async |_| Ok(()),
    )
    .await
    .expect("step");
    run.pause_over();
    run.info("Migrations run: Saltbox migrate-a");
    run.pause_below();
    indicatif::TermLike::write_line(&term, "PLAY [migrate-a]").expect("write");
    run.step(Labels::new("Validating", "Validated"), async |_| Ok(()))
        .await
        .expect("step");
    run.finish();
    insta::assert_snapshot!(term.contents(), @r"
    PLAY [migrate-a]
    sb demo
    ├── ✓ Checked for new announcements                           0.0s
    │   › Migrations run: Saltbox migrate-a
    ╰── ✓ Validated                                               0.0s
    ");
}

/// A live block whose every render differs, on `screen`.
fn changing_block(screen: &crate::block::Screen) -> Block {
    let renders = AtomicUsize::new(0);
    Block::new(move |_| format!("frame {}", renders.fetch_add(1, Ordering::SeqCst)))
        .on(screen.clone())
}

/// A block's frame tick draws only while the live part is drawn: not
/// once the restore hook ran, the run ended, or while paused.
#[tokio::test]
async fn a_blocks_tick_draws_only_while_drawing() {
    for flag in ["stop", "ended", "paused"] {
        let screen = crate::block::Screen::new(8, 40);
        let block = changing_block(&screen);
        let run = Runner::start_block("sb demo", &Shutdown::new(), None, Options::default(), block);
        {
            let mut state = lock(&run.shared);
            let before = screen.block_bytes();
            state.tick();
            assert!(screen.block_bytes() > before, "{flag}: a tick draws");
            match flag {
                "stop" => state.stop.store(true, Ordering::SeqCst),
                "ended" => state.ended = true,
                _ => state.paused = true,
            }
            let before = screen.block_bytes();
            state.tick();
            assert_eq!(screen.block_bytes(), before, "{flag}: no frame");
        }
        run.finish();
    }
}

/// Once the restore hook ran, `suspend` runs its closure alone.
#[tokio::test]
async fn suspend_after_the_restore_hook_runs_the_closure_alone() {
    let screen = crate::block::Screen::new(8, 40);
    let mut run = Runner::start_block(
        "sb demo",
        &Shutdown::new(),
        None,
        Options::default(),
        changing_block(&screen),
    );
    lock(&run.shared).stop.store(true, Ordering::SeqCst);
    let before = screen.block_bytes();
    let mut ran = false;
    run.suspend(|| ran = true);
    assert!(ran);
    assert_eq!(screen.block_bytes(), before);
    run.finish();
}

/// A tree runner paused over the alternate screen: `suspend` runs its
/// closure alone, the live area left as drawn (no move, no redraw).
#[tokio::test]
async fn a_paused_tree_runners_suspend_runs_the_closure_alone() {
    let (term, options) = screen();
    let mut run = Runner::start("sb demo", &Shutdown::new(), None, options);
    run.step(Labels::new("Reading", "Read"), async |_| Ok(()))
        .await
        .expect("step");
    run.pause_over();
    let _ = term.moves_since_last_check();
    let mut ran = false;
    run.suspend(|| ran = true);
    assert!(ran);
    assert_eq!(term.moves_since_last_check(), "");
    run.resume(false);
    run.finish();
}

/// A live tree runner's frame tick skips redraws when no step is running
/// and nothing is throttled, and still flushes a deferred throttled redraw
/// after the last step finishes.
#[tokio::test]
async fn idle_tick_skips_redraw_but_flushes_pending_throttle() {
    let (_term, options) = screen();
    let run = Runner::start("sb demo", &Shutdown::new(), None, options);
    {
        let mut state = lock(&run.shared);
        state.throttle.on = true;
        state.throttle.renders = 0;
        // Idle (no running steps, no pending throttle): tick skips redraw.
        state.tick();
        assert_eq!(state.throttle.renders, 0, "idle tick should not redraw");
        // A running step triggers a redraw on tick.
        let now = state.clock.now();
        let id = state.tree.add(None, Labels::new("Working", "Worked"), now);
        state.tick();
        assert_eq!(state.throttle.renders, 1, "running step redraws on tick");
        // Finishing within < FRAME defers via throttle.pending; tick flushes
        // it once even though no step is running anymore.
        state.tree.finish(id, crate::tree::Status::Done, now);
        state.redraw_soon();
        assert!(state.throttle.pending, "redraw within FRAME is deferred");
        assert_eq!(state.throttle.renders, 1);
        state.tick();
        assert!(!state.throttle.pending, "tick clears pending throttle");
        assert_eq!(state.throttle.renders, 2, "tick flushes deferred draw");
        // Subsequent idle tick again skips redraw.
        state.tick();
        assert_eq!(
            state.throttle.renders, 2,
            "idle tick after flush should not redraw"
        );
    }
    run.finish();
}
