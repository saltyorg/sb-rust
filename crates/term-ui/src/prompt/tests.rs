use super::*;

fn no_tty() -> std::io::Result<File> {
    Err(std::io::Error::from_raw_os_error(6))
}

#[test]
fn a_given_answer_is_used_without_asking() {
    for answer in [true, false] {
        let asked = confirm_on(
            "Do you want to update",
            Some(answer),
            "--yes",
            &Shutdown::new(),
            true,
            || unreachable!("not asked"),
        );
        assert_eq!(asked.expect("answered"), answer);
    }
}

/// No terminal and no answer: an error naming the flag, never a hang.
#[test]
fn without_a_terminal_the_error_names_the_flag() {
    let err = confirm_on(
        "Do you want to update",
        None,
        "--yes",
        &Shutdown::new(),
        false,
        no_tty,
    )
    .expect_err("no terminal");
    assert!(matches!(err, PromptError::NoTerminal { flag: "--yes", .. }));
    assert_eq!(
        err.to_string(),
        "can't ask \"Do you want to update\": no terminal (No such device or address \
         (os error 6)); answer it with --yes"
    );
}

/// The rule on its own, for a command's up-front check: no terminal,
/// or one sb isn't in the foreground of, is a reason; the same
/// reasons as the confirm's.
#[test]
fn the_terminal_rule_gives_the_confirms_reasons() {
    assert_eq!(
        open_terminal(no_tty).expect_err("no terminal"),
        "no terminal (No such device or address (os error 6))"
    );
    let file = tempfile::tempfile().expect("file");
    assert_eq!(
        open_terminal(|| Ok(file)).expect_err("not a terminal"),
        "sb runs in the background"
    );
}

/// While a runner draws, nothing is asked (the question would share
/// the screen with its live lines), terminal or not.
#[test]
fn while_a_runner_draws_nothing_is_asked() {
    let err = confirm_on(
        "Do you want to update",
        None,
        "--yes",
        &Shutdown::new(),
        true,
        || unreachable!("no terminal opened"),
    )
    .expect_err("refused");
    assert_eq!(
        err.to_string(),
        "can't ask \"Do you want to update\" while the runner draws"
    );
}

/// A file that isn't a terminal reads as the background (its group
/// can't be read), so it is refused the same way.
#[test]
fn a_file_that_isnt_a_terminal_is_refused() {
    let file = tempfile::tempfile().expect("file");
    let err = confirm_on(
        "Do you want to update",
        None,
        "--yes",
        &Shutdown::new(),
        false,
        || Ok(file),
    )
    .expect_err("not a terminal");
    assert_eq!(
        err.to_string(),
        "can't ask \"Do you want to update\": sb runs in the background; answer it \
         with --yes"
    );
}

/// The forced exit's hook, which leaves the alternate screen, is
/// registered before the screen is switched: a second signal between
/// the two still leaves it.
#[test]
fn the_screens_hook_comes_before_the_switch() {
    let shutdown = Shutdown::new();
    let file = tempfile::tempfile().expect("a file");
    let order = Mutex::new(Vec::new());
    let screen = Screen::enter_with(
        &file,
        |hook| {
            order.lock().expect("order").push("hook");
            shutdown.on_forced_exit(hook)
        },
        |_| {
            order.lock().expect("order").push("switch");
            Ok(())
        },
    )
    .expect("entered");
    drop(screen);
    assert_eq!(*order.lock().expect("order"), ["hook", "switch"]);
}

/// On the alternate screen, the confirm's own rules first: a given
/// answer asks nothing, a live runner refuses, and without a terminal
/// (or from the background) the error names the flag; no screen is
/// switched then (a file that isn't a terminal stays empty).
#[test]
fn the_alternate_screens_confirm_keeps_the_confirms_rules() {
    let shutdown = Shutdown::new();
    let ask = |answer, live, terminal: Box<dyn FnOnce() -> std::io::Result<File>>| {
        confirm_over_on(
            "Run all migration tags?",
            "The following tags need to be run to handle migrations:",
            answer,
            "--migrations",
            &shutdown,
            Here {
                runner_live: live,
                alternate: true,
            },
            terminal,
        )
    };
    for answer in [true, false] {
        let asked = ask(Some(answer), true, Box::new(|| unreachable!("not asked")));
        assert_eq!(asked.expect("answered"), answer);
    }
    let err =
        ask(None, true, Box::new(|| unreachable!("no terminal opened"))).expect_err("refused");
    assert!(matches!(err, PromptError::RunnerLive(_)), "{err}");
    let err = ask(None, false, Box::new(no_tty)).expect_err("no terminal");
    assert!(
        matches!(
            err,
            PromptError::NoTerminal {
                flag: "--migrations",
                ..
            }
        ),
        "{err}"
    );
    let file = tempfile::tempfile().expect("file");
    let seen = file.try_clone().expect("clone");
    let err = ask(None, false, Box::new(|| Ok(file))).expect_err("not a terminal");
    assert!(
        err.to_string().contains("sb runs in the background"),
        "{err}"
    );
    assert_eq!(seen.metadata().expect("metadata").len(), 0);
}

/// A signal that ended the run before the question took the terminal
/// interrupts it, unasked; a command's own request doesn't, and
/// neither does nothing at all.
#[test]
fn a_signal_before_the_question_interrupts_it() {
    let shutdown = Shutdown::new();
    std::assert_matches!(unasked_if_interrupted(&shutdown), Ok(()));
    let requested = Shutdown::new();
    let _ = requested.request(3);
    std::assert_matches!(unasked_if_interrupted(&requested), Ok(()));
    for signal in [rustix::process::Signal::INT, rustix::process::Signal::TERM] {
        let signalled = Shutdown::new();
        signalled.signalled(signal.as_raw());
        assert!(matches!(
            unasked_if_interrupted(&signalled),
            Err(PromptError::Interrupted)
        ));
    }
}

/// The terminal's modes go back after the question only once the
/// confirm has left it.
#[test]
fn the_modes_go_back_only_after_leaving() {
    let open = Mutex::new(true);
    let mut put = 0;
    if_left(&open, || put += 1);
    assert_eq!(put, 0);
    *open.lock().expect("lock") = false;
    if_left(&open, || put += 1);
    assert_eq!(put, 1);
}

/// The question's read decides the confirm's ending: the line's
/// answer; Ctrl-C (console's raise) interrupted at once; a gone
/// terminal interrupted when its hangup's signal comes, else failed;
/// any other failure failed at once.
#[test]
fn the_read_decides_the_ending() {
    let question = "Do you want to update";
    let none = Duration::ZERO;
    let quiet = Shutdown::new();
    assert!(answered_with(question, Ok("yes".to_owned()), &quiet, none).expect("yes"));
    assert!(!answered_with(question, Ok("nay".to_owned()), &quiet, none).expect("no"));
    let ctrl_c = std::io::Error::new(std::io::ErrorKind::Interrupted, "read interrupted");
    assert!(matches!(
        answered_with(question, Err(ctrl_c), &quiet, Duration::from_secs(10)),
        Err(PromptError::Interrupted)
    ));
    let eio = || std::io::Error::from_raw_os_error(5);
    let hung_up = Shutdown::new();
    hung_up.signalled(rustix::process::Signal::HUP.as_raw());
    assert!(matches!(
        answered_with(question, Err(eio()), &hung_up, none),
        Err(PromptError::Interrupted)
    ));
    let err =
        answered_with(question, Err(eio()), &quiet, Duration::from_millis(10)).expect_err("failed");
    assert!(matches!(err, PromptError::Failed { .. }), "{err}");
    // A key read that began after the hangup: console opens
    // `/dev/tty`, which the hangup took from the session.
    assert!(matches!(
        answered_with(
            question,
            Err(std::io::Error::from_raw_os_error(6)),
            &hung_up,
            none
        ),
        Err(PromptError::Interrupted)
    ));
    let err = answered_with(
        question,
        Err(std::io::Error::other("other")),
        &hung_up,
        Duration::from_secs(10),
    )
    .expect_err("failed");
    assert_eq!(
        err.to_string(),
        "can't ask \"Do you want to update\": other"
    );
}

/// The confirm waits for the question's answer, whatever comes first.
#[test]
fn the_answer_is_waited_for() {
    let (answer, answered) = mpsc::channel();
    let sent = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        answer.send(Ok("yes".to_owned())).expect("send");
    });
    let waited = wait_for_answer(&answered, &Shutdown::new(), Duration::from_millis(5));
    assert!(matches!(waited, Waited::Answer(Ok(ref line)) if line == "yes"));
    sent.join().expect("sender");
}

/// A signal that ends the run while the question waits ends the wait
/// (the question is left on its thread), however late it comes.
#[test]
fn a_signal_ends_the_wait() {
    let shutdown = Shutdown::new();
    let (_answer, answered) = mpsc::channel::<std::io::Result<String>>();
    let signalled = shutdown.clone();
    let signal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        signalled.signalled(rustix::process::Signal::TERM.as_raw());
    });
    let started = Instant::now();
    let waited = wait_for_answer(&answered, &shutdown, Duration::from_millis(5));
    assert!(matches!(waited, Waited::Signalled), "{waited:?}");
    assert!(started.elapsed() >= Duration::from_millis(50));
    signal.join().expect("signal");
}

/// A command's own request to end isn't a signal: the question is
/// still waited for (as [`unasked_if_interrupted`] still asks it).
#[test]
fn a_request_to_end_does_not_end_the_wait() {
    let shutdown = Shutdown::new();
    let _ = shutdown.request(3);
    let (answer, answered) = mpsc::channel();
    let sent = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        answer.send(Ok(String::new())).expect("send");
    });
    let waited = wait_for_answer(&answered, &shutdown, Duration::from_millis(5));
    assert!(matches!(waited, Waited::Answer(Ok(_))), "{waited:?}");
    sent.join().expect("sender");
}

/// A question's thread that ends without an answer is a failure, not
/// a wait forever.
#[test]
fn a_question_that_ends_unanswered_fails() {
    let (answer, answered) = mpsc::channel::<std::io::Result<String>>();
    drop(answer);
    let waited = wait_for_answer(&answered, &Shutdown::new(), Duration::from_millis(5));
    assert!(matches!(waited, Waited::Answer(Err(_))), "{waited:?}");
}

/// A gone terminal's read waits for its hangup's signal, within the
/// bound; with no signal it gives up at the bound.
#[test]
fn a_hangup_is_waited_for_within_the_bound() {
    let shutdown = Shutdown::new();
    let started = Instant::now();
    assert!(!signalled_within(
        &shutdown,
        Duration::from_millis(40),
        Duration::from_millis(5)
    ));
    assert!(started.elapsed() >= Duration::from_millis(40));
    let signalled = shutdown.clone();
    let signal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        signalled.signalled(rustix::process::Signal::HUP.as_raw());
    });
    assert!(signalled_within(
        &shutdown,
        Duration::from_secs(10),
        Duration::from_millis(5)
    ));
    signal.join().expect("signal");
}

/// The end of a read, EIO and ENXIO say the terminal is gone; other
/// errors don't.
#[test]
fn eof_eio_and_enxio_say_the_terminal_is_gone() {
    assert!(gone(&std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "Reached end of file"
    )));
    assert!(gone(&std::io::Error::from_raw_os_error(5)));
    assert!(gone(&std::io::Error::from_raw_os_error(6)));
    assert!(!gone(&std::io::Error::from_raw_os_error(4)));
    assert!(!gone(&std::io::Error::other("other")));
}

/// Once left, the question's writes fail and the confirm's own ending
/// is written: the drawing is shut off.
#[test]
fn a_left_question_draws_nothing_more() {
    let file = tempfile::tempfile().expect("file");
    let mut gate = Gate::new(file.try_clone().expect("clone"));
    gate.write_all(b"? Do you want to update [y/N] ")
        .expect("drawn while open");
    gate.flush().expect("flushed while open");
    abandon(&gate.open, &file);
    std::assert_matches!(gate.write_all(b"y"), Err(_));
    std::assert_matches!(gate.flush(), Err(_));
    let mut text = String::new();
    let mut read = file;
    std::io::Seek::rewind(&mut read).expect("rewind");
    std::io::Read::read_to_string(&mut read, &mut text).expect("read");
    assert_eq!(text, "? Do you want to update [y/N] \u{1b}[?25h\n");
}

/// The question's thread blocks every signal but SIGINT (console's
/// raise for Ctrl-C) and the job control ones, read back from its
/// `SigBlk` line (`proc_pid_status(5)`: signal `n` is bit `n - 1`).
#[test]
fn the_questions_thread_takes_only_sigint() {
    use rustix::process::Signal;
    let mask = std::thread::spawn(|| {
        only_consoles_signal();
        let status = std::fs::read_to_string("/proc/thread-self/status").expect("status");
        let mask = status
            .lines()
            .find_map(|line| line.strip_prefix("SigBlk:"))
            .expect("SigBlk");
        u64::from_str_radix(mask.trim(), 16).expect("hex")
    })
    .join()
    .expect("thread");
    let bit = |signal: Signal| 1u64 << (signal.as_raw() - 1);
    for signal in [Signal::INT, Signal::TSTP, Signal::TTIN, Signal::TTOU] {
        assert_eq!(mask & bit(signal), 0, "{signal:?} {mask:x}");
    }
    for signal in [
        Signal::TERM,
        Signal::HUP,
        Signal::QUIT,
        Signal::CHILD,
        Signal::WINCH,
    ] {
        assert_ne!(mask & bit(signal), 0, "{signal:?} {mask:x}");
    }
}

/// The whole line is the answer: `y` or `yes` in any case, spaces
/// around trimmed; anything else declines, never the last `y` typed.
#[test]
fn only_y_or_yes_accepts() {
    for line in ["y", "Y", " yes ", "YES", "Yes", "\tyes"] {
        assert!(accepts(line), "{line:?}");
    }
    for line in [
        "",
        "  ",
        "n",
        "no",
        "nay",
        "no thank you",
        "yes please",
        "ye",
        "yy",
        "y y",
    ] {
        assert!(!accepts(line), "{line:?}");
    }
}

fn rendered(colour: bool, render: impl Fn(&YesNo, &mut String) -> fmt::Result) -> String {
    let mut text = String::new();
    render(
        &YesNo {
            palette: Palette { colour },
        },
        &mut text,
    )
    .expect("render");
    text
}

#[test]
fn the_prompt_is_dialoguers_layout() {
    let asked = rendered(false, |theme, f| {
        theme.format_input_prompt(f, "Do you want to update", None)
    });
    assert_eq!(asked, "? Do you want to update [y/N] ");
    let answered = |line| {
        rendered(false, |theme, f| {
            theme.format_input_prompt_selection(f, "Do you want to update", line)
        })
    };
    assert_eq!(answered(" Yes "), "? Do you want to update yes");
    assert_eq!(answered("nay"), "? Do you want to update no");
    assert_eq!(answered(""), "? Do you want to update no");
}

/// With colour, the marks are painted; the question stays plain.
#[test]
fn colour_paints_the_marks_only() {
    let text = rendered(true, |theme, f| {
        theme.format_input_prompt(f, "Do you want to update", None)
    });
    let theme = sb_cli_core::theme::current();
    assert_eq!(
        text,
        format!(
            "{} Do you want to update {} ",
            paint(theme, Role::Accent, true, "?"),
            paint(theme, Role::Muted, true, "[y/N]")
        )
    );
}
