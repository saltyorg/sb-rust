use super::*;

/// `Debug` shows the ending and the token, under a hold too (it never
/// takes the holds' lock); a restore hook shows its id.
#[test]
fn debug_shows_the_ending() {
    let shutdown = Shutdown::new();
    let hook = shutdown.on_forced_exit(|| {});
    let hold = shutdown.hold();
    assert_eq!(
        format!("{shutdown:?}"),
        "Shutdown { ending: None, cancelled: false, .. }"
    );
    drop(hold);
    let _ = shutdown.request(3);
    assert_eq!(
        format!("{shutdown:?}"),
        "Shutdown { ending: Some(Ending { code: 3, signal: None }), cancelled: true, .. }"
    );
    let shown = format!("{hook:?}");
    assert!(shown.starts_with("RestoreHook { id: "), "{shown}");
    assert!(shown.ends_with(", .. }"), "{shown}");
}

/// Every case of the signals thread's decision (cli-core spec, and exec
/// decisions 2 and 12): outside a hold, the first SIGINT or SIGTERM
/// cancels, a second forces the exit, and SIGQUIT is the hard escape;
/// while an attached child holds the signals, SIGINT and SIGQUIT are
/// noted only (never counted), and SIGTERM cancels, then forces.
#[test]
fn the_signals_thread_decides_each_case() {
    use signal_hook::consts::{SIGINT, SIGQUIT, SIGTERM};
    for signal in [SIGINT, SIGTERM] {
        assert_eq!(decide(None, false, signal), Act::Cancel, "{signal}");
        assert_eq!(decide(Some(SIGINT), false, signal), Act::ForcedExit(SIGINT));
        assert_eq!(
            decide(Some(SIGTERM), false, signal),
            Act::ForcedExit(SIGTERM)
        );
    }
    assert_eq!(decide(None, false, SIGQUIT), Act::HardEscape);
    assert_eq!(decide(Some(SIGINT), false, SIGQUIT), Act::HardEscape);
    for signal in [SIGINT, SIGQUIT] {
        assert_eq!(decide(None, true, signal), Act::Note, "{signal}");
        // During a forwarded SIGTERM's grace: still not counted.
        assert_eq!(decide(Some(SIGTERM), true, signal), Act::Note, "{signal}");
    }
    assert_eq!(decide(None, true, SIGTERM), Act::Cancel);
    assert_eq!(
        decide(Some(SIGTERM), true, SIGTERM),
        Act::ForcedExit(SIGTERM)
    );
}

/// A held signal interrupts the run only if the attached child died of
/// it; one the child survived (or never got from sb) doesn't.
#[test]
fn a_held_signal_counts_only_if_the_child_died_of_it() {
    use signal_hook::consts::{SIGINT, SIGQUIT, SIGTERM};
    let shutdown = Shutdown::new();
    let hold = shutdown.hold();
    assert!(shutdown.held());
    assert_eq!(read(&shutdown, SIGINT), Act::Note);
    assert!(
        !shutdown.token().is_cancelled(),
        "a held SIGINT doesn't cancel"
    );
    assert!(!hold.child_ended_by(None), "it exited");
    assert!(!hold.child_ended_by(Some(SIGQUIT)), "sb got no SIGQUIT");
    assert!(!shutdown.interrupted());
    assert!(hold.child_ended_by(Some(SIGINT)));
    assert!(shutdown.interrupted());
    assert_eq!(shutdown.signal(), Some(SIGINT));
    drop(hold);
    assert!(!shutdown.held());
    // A signal read before the hold was decided outside it.
    let again = Shutdown::new();
    assert_eq!(read(&again, SIGQUIT), Act::HardEscape);
    let hold = again.hold();
    assert!(!hold.child_ended_by(Some(SIGQUIT)), "read before the hold");
    drop(hold);
    // A SIGTERM isn't held: it went the usual way.
    let terminated = Shutdown::new();
    let hold = terminated.hold();
    assert_eq!(read(&terminated, SIGTERM), Act::Cancel);
    assert!(!hold.child_ended_by(Some(SIGTERM)));
}

/// A copy of the first SIGTERM or SIGHUP inside the repeat window isn't
/// a second signal (decision 9; a relayed copy under sudo, an
/// interactive bash's re-sent hangup): inside it, no; at its edge and
/// past it, a second signal as before. Another signal, or SIGINT,
/// is never a repeat. The clock is injected (M-MOCKABLE-SYSCALLS).
#[test]
fn a_repeat_within_the_window_is_not_a_second_signal() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
    let repeats = |first, signal, now| repeats(first, signal, now, REPEAT_WINDOW);
    let at = Instant::now();
    let inside = at + REPEAT_WINDOW / 2;
    let just_inside = at + REPEAT_WINDOW.saturating_sub(Duration::from_nanos(1));
    let edge = at + REPEAT_WINDOW;
    let past = at + REPEAT_WINDOW * 2;
    for signal in [SIGTERM, SIGHUP] {
        assert!(repeats((signal, at), signal, at), "{signal}");
        assert!(repeats((signal, at), signal, inside), "{signal}");
        assert!(repeats((signal, at), signal, just_inside), "{signal}");
        assert!(!repeats((signal, at), signal, edge), "{signal}");
        assert!(!repeats((signal, at), signal, past), "{signal}");
    }
    // Two SIGINTs still force the exit (decision 9).
    assert!(!repeats((SIGINT, at), SIGINT, inside));
    assert!(!repeats((SIGQUIT, at), SIGQUIT, inside));
    // A session scope's stop sends SIGTERM, then SIGHUP (SendSIGHUP):
    // inside the window either is a copy of the other, whichever came
    // first; past it, a second signal.
    assert!(repeats((SIGTERM, at), SIGHUP, inside));
    assert!(repeats((SIGHUP, at), SIGTERM, inside));
    assert!(!repeats((SIGTERM, at), SIGHUP, edge));
    assert!(!repeats((SIGHUP, at), SIGTERM, past));
    // SIGINT pairs with neither, however soon.
    assert!(!repeats((SIGINT, at), SIGTERM, inside));
    assert!(!repeats((SIGTERM, at), SIGINT, inside));
    assert!(!repeats((SIGHUP, at), SIGINT, inside));
    // A clock that went backwards (it can't, `Instant` is monotonic)
    // reads as inside.
    assert!(repeats((SIGTERM, inside), SIGTERM, at));
    // The window given is the one used: a test build's wider one
    // (`repeat_window`) keeps a copy past 250 ms.
    let wide = Duration::from_secs(30);
    assert!(super::repeats((SIGHUP, at), SIGHUP, past, wide));
    assert!(!super::repeats((SIGHUP, at), SIGHUP, at + wide, wide));
    // A change detector (kept as one, the maintainer, 2026-11-26): the
    // spec's 250 ms window; the cases above use the constant, so only
    // this sees the number move.
    assert_eq!(REPEAT_WINDOW, Duration::from_millis(250));
}

/// SIGHUP is decided as SIGTERM is (decision 2), under a hold too
/// (exec decision 12): the first cancels, a second forces the exit by
/// the first, and it is never held.
#[test]
fn a_hangup_is_decided_as_sigterm_is() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    for held in [false, true] {
        assert_eq!(decide(None, held, SIGHUP), Act::Cancel, "{held}");
        assert_eq!(decide(Some(SIGHUP), held, SIGHUP), Act::ForcedExit(SIGHUP));
        assert_eq!(decide(Some(SIGHUP), held, SIGTERM), Act::ForcedExit(SIGHUP));
    }
    assert_eq!(decide(Some(SIGINT), false, SIGHUP), Act::ForcedExit(SIGINT));
    assert_eq!(slot(SIGHUP), None);
    assert_eq!(signal_exit_code(SIGHUP), 129);
}

/// `SigIgn` in `/proc/self/status` (`proc_pid_status(5)`): SIGHUP is bit 0 of the
/// hex mask. Missing or malformed reads as not ignored, so a hangup
/// cancels.
#[test]
fn the_status_says_whether_sighup_is_ignored() {
    use signal_hook::consts::{SIGHUP, SIGINT};
    let status = |mask: &str| {
        format!(
            "Name:\tsb\nSigBlk:\t0000000000000000\nSigIgn:\t{mask}\nSigCgt:\t0000000000004002\n"
        )
    };
    assert!(ignored_in(&status("0000000000000001"), SIGHUP));
    assert!(ignored_in(&status("0000000000001001"), SIGHUP));
    assert!(!ignored_in(&status("0000000000001000"), SIGHUP));
    assert!(ignored_in(&status("0000000000000002"), SIGINT));
    assert!(!ignored_in(&status("0000000000000002"), SIGHUP));
    assert!(!ignored_in(
        "Name:\tsb\nSigCgt:\t0000000000000001\n",
        SIGHUP
    ));
    assert!(!ignored_in(&status("not hex"), SIGHUP));
    assert!(!ignored_in(&status(""), SIGHUP));
    assert!(!ignored_in("", SIGHUP));
    assert!(!ignored_in(&status("ffffffffffffffff"), 0));
    assert!(!ignored_in(&status("ffffffffffffffff"), 65));
}

/// Each held signal has its own slot; nothing else has one.
#[test]
fn only_sigint_and_sigquit_have_slots() {
    use signal_hook::consts::{SIGINT, SIGQUIT, SIGTERM};
    assert_eq!(slot(SIGINT), Some(0));
    // A change detector (kept as one, the maintainer, 2026-11-26):
    // SIGINT's place in `HELD`, the order the delivery flags are
    // registered in.
    assert_eq!(SIGINT_SLOT, 0);
    assert_eq!(slot(SIGQUIT), Some(1));
    assert_eq!(slot(SIGTERM), None);
}

/// With nothing delivered, a hold starts and ends at once: the wait for
/// undecided deliveries is only for those.
#[test]
fn a_hold_with_nothing_pending_does_not_wait() {
    let shutdown = Shutdown::new();
    let start = std::time::Instant::now();
    drop(shutdown.hold());
    assert!(start.elapsed() < SETTLE / 2, "{:?}", start.elapsed());
}

/// A hold's `Debug` names it and shows no state (it never locks).
#[test]
fn a_hold_debugs_without_its_state() {
    assert_eq!(format!("{:?}", Shutdown::new().hold()), "Hold { .. }");
}

/// Holds nest: the signals stay held until the last one ends.
#[test]
fn holds_nest() {
    let shutdown = Shutdown::new();
    let outer = shutdown.hold();
    let inner = shutdown.hold();
    drop(inner);
    assert!(shutdown.held());
    drop(outer);
    assert!(!shutdown.held());
}

/// A note lasts until the last hold ends or a child is credited with
/// it, whichever is first; a later child isn't credited again.
#[test]
fn a_note_lasts_until_the_last_hold_ends_or_is_used() {
    use signal_hook::consts::SIGINT;
    let shutdown = Shutdown::new();
    let outer = shutdown.hold();
    assert_eq!(read(&shutdown, SIGINT), Act::Note);
    // An inner hold starting keeps what the outer one noted.
    let inner = shutdown.hold();
    drop(inner);
    assert!(outer.child_ended_by(Some(SIGINT)), "the outer hold sees it");
    assert!(!outer.child_ended_by(Some(SIGINT)), "used up");
    drop(outer);
    let first = Shutdown::new();
    let hold = first.hold();
    assert_eq!(read(&first, SIGINT), Act::Note);
    drop(hold);
    let hold = first.hold();
    assert!(
        !hold.child_ended_by(Some(SIGINT)),
        "cleared with the last hold"
    );
}

/// The signals thread reads a delivery late: a hold that ends meanwhile
/// waits, so a Ctrl-C delivered during it is noted, not counted.
#[test]
fn a_hold_ends_only_after_its_deliveries_are_read() {
    use signal_hook::consts::SIGINT;
    let shutdown = Shutdown::new();
    let hold = shutdown.hold();
    deliver(&shutdown, SIGINT);
    let late = read_later(&shutdown, SIGINT);
    drop(hold);
    assert_eq!(late.join().ok(), Some(Act::Note));
    assert!(!shutdown.token().is_cancelled());
}

/// The child's death can reach exec before sb's own copy of the signal
/// is read: the question waits for it.
#[test]
fn a_child_s_death_waits_for_sb_s_copy_of_the_signal() {
    use signal_hook::consts::SIGINT;
    let shutdown = Shutdown::new();
    let hold = shutdown.hold();
    deliver(&shutdown, SIGINT);
    let late = read_later(&shutdown, SIGINT);
    assert!(hold.child_ended_by(Some(SIGINT)));
    assert_eq!(late.join().ok(), Some(Act::Note));
}

/// A delivery before the hold, read after it began, is decided as
/// outside it: the child, spawned after, never got it.
#[test]
fn a_signal_before_the_hold_is_decided_outside_it() {
    use signal_hook::consts::SIGINT;
    let shutdown = Shutdown::new();
    deliver(&shutdown, SIGINT);
    let late = read_later(&shutdown, SIGINT);
    let hold = shutdown.hold();
    assert_eq!(late.join().ok(), Some(Act::Cancel));
    drop(hold);
}

/// Once a child died of a held signal (the run is interrupted), the
/// next signal forces the exit, as a second signal does.
#[test]
fn the_signal_after_a_child_s_interruption_forces_the_exit() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let shutdown = Shutdown::new();
    let hold = shutdown.hold();
    assert_eq!(read(&shutdown, SIGINT), Act::Note);
    assert!(hold.child_ended_by(Some(SIGINT)));
    drop(hold);
    assert_eq!(shutdown.step(None, SIGTERM), Act::ForcedExit(SIGINT));
    // A command's own request isn't a signal: the next one cancels.
    let requested = Shutdown::new();
    let _ = requested.request(3);
    assert_eq!(requested.step(None, SIGINT), Act::Cancel);
}

/// A SIGINT sb raised at itself (console, for Ctrl-C at a prompt) is
/// recorded the moment the raise returns, before the signals thread
/// reads it; the thread's read of that delivery then does nothing,
/// and the next signal forces the exit.
#[test]
fn a_raised_interrupt_is_recorded_at_once() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let shutdown = Shutdown::new();
    assert!(!shutdown.interrupt_raised(), "nothing delivered");
    deliver(&shutdown, SIGINT);
    assert!(shutdown.interrupt_raised());
    assert_eq!(shutdown.signal(), Some(SIGINT));
    assert!(shutdown.token().is_cancelled());
    assert!(!shutdown.holds.pending(), "decided");
    assert!(shutdown.interrupt_raised(), "and stays so");
    assert_eq!(shutdown.step(None, SIGINT), Act::Raised);
    assert_eq!(shutdown.step(None, SIGTERM), Act::ForcedExit(SIGINT));
}

/// A Ctrl-C delivered after the raise was decided, before the thread
/// read either, is a second signal: the thread's one read forces the
/// exit.
#[test]
fn a_ctrl_c_after_a_raised_interrupt_forces_the_exit() {
    use signal_hook::consts::SIGINT;
    let shutdown = Shutdown::new();
    deliver(&shutdown, SIGINT);
    assert!(shutdown.interrupt_raised());
    deliver(&shutdown, SIGINT);
    assert_eq!(shutdown.step(None, SIGINT), Act::ForcedExit(SIGINT));
}

/// A raised SIGINT the thread decided first is not decided again; one
/// that would be a second signal, or that a hold notes, is left to the
/// thread; after a command's own request it isn't an interruption.
#[test]
fn a_raised_interrupt_is_decided_once_as_the_thread_would() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let read_first = Shutdown::new();
    assert_eq!(read(&read_first, SIGINT), Act::Cancel);
    assert!(read_first.interrupt_raised());
    assert_eq!(read(&read_first, SIGINT), Act::ForcedExit(SIGINT));

    let second = Shutdown::new();
    assert_eq!(read(&second, SIGTERM), Act::Cancel);
    deliver(&second, SIGINT);
    assert!(second.interrupt_raised(), "interrupted by the SIGTERM");
    assert!(second.holds.pending(), "left to the thread");
    assert_eq!(second.step(None, SIGINT), Act::ForcedExit(SIGTERM));

    let under_hold = Shutdown::new();
    let hold = under_hold.hold();
    deliver(&under_hold, SIGINT);
    assert!(!under_hold.interrupt_raised());
    assert_eq!(under_hold.step(None, SIGINT), Act::Note);
    drop(hold);

    // After a command's own request the raised SIGINT isn't the
    // ending, but it is counted: the next signal is a second.
    let requested = Shutdown::new();
    let _ = requested.request(3);
    deliver(&requested, SIGINT);
    assert!(!requested.interrupt_raised());
    assert_eq!(requested.requested(), Some(3));
    assert_eq!(requested.step(None, SIGINT), Act::Raised);
    assert_eq!(requested.step(None, SIGTERM), Act::ForcedExit(SIGINT));

    // After a request and a SIGTERM the thread counted, a raised
    // SIGINT is a second signal, left to the thread.
    let terminated = Shutdown::new();
    let _ = terminated.request(3);
    assert_eq!(read(&terminated, SIGTERM), Act::Cancel);
    deliver(&terminated, SIGINT);
    assert!(!terminated.interrupt_raised());
    assert_eq!(terminated.step(None, SIGINT), Act::ForcedExit(SIGTERM));
}

/// What signal-hook's handler does at delivery (`flag::register`).
fn deliver(shutdown: &Shutdown, signal: i32) {
    if let Some(slot) = slot(signal) {
        shutdown.holds.arrived[slot].store(true, Ordering::SeqCst);
    }
}

/// Deliver and read `signal` at once, as the signals thread does.
fn read(shutdown: &Shutdown, signal: i32) -> Act {
    deliver(shutdown, signal);
    shutdown.step(None, signal)
}

/// The signals thread reading `signal` late.
fn read_later(shutdown: &Shutdown, signal: i32) -> std::thread::JoinHandle<Act> {
    let shutdown = shutdown.clone();
    std::thread::spawn(move || {
        // Well inside DELIVERY, so a loaded machine still has slack.
        std::thread::sleep(Duration::from_millis(20));
        shutdown.step(None, signal)
    })
}

#[test]
fn nothing_is_requested_at_first() {
    let shutdown = Shutdown::new();
    assert_eq!(shutdown.requested(), None);
    assert!(!shutdown.token().is_cancelled());
}

#[test]
fn a_request_cancels_the_token_and_keeps_its_code() {
    let shutdown = Shutdown::new();
    let token = shutdown.token();
    assert!(shutdown.request(5));
    assert!(token.is_cancelled());
    assert_eq!(shutdown.requested(), Some(5));
}

/// A command may end the run successfully (sb-go's `Shutdown(ctx, 0)`):
/// 0 is a code like any other, not "nothing requested".
#[test]
fn a_request_for_0_is_recorded() {
    let shutdown = Shutdown::new();
    let _ = shutdown.request(0);
    assert_eq!(shutdown.requested(), Some(0));
}

/// The first request decides the exit code; later ones don't change it.
#[test]
fn the_first_request_wins() {
    let shutdown = Shutdown::new();
    assert!(shutdown.request(130));
    assert!(!shutdown.request(143));
    assert_eq!(shutdown.requested(), Some(130));
}

/// A snapshot is frozen: a signal after it doesn't change it, so the
/// log and the screen (both read from it) agree.
#[test]
fn a_snapshot_does_not_change_after_a_later_signal() {
    let shutdown = Shutdown::new();
    let before = shutdown.snapshot();
    shutdown.signalled(signal_hook::consts::SIGINT);
    assert_eq!(before.requested(), None);
    assert!(!before.token().is_cancelled());
    let after = shutdown.snapshot();
    assert_eq!(after.requested(), Some(130));
    assert!(after.interrupted());
    assert!(after.token().is_cancelled());
}

/// A signal's code is the shell convention, 128 + the signal number.
#[test]
fn signal_codes_follow_the_shell_convention() {
    assert_eq!(signal_exit_code(signal_hook::consts::SIGINT), 130);
    assert_eq!(signal_exit_code(signal_hook::consts::SIGTERM), 143);
}

/// Hooks run in order; a removed one doesn't, a panicking one doesn't
/// stop the rest.
#[test]
fn restore_hooks_run_unless_removed_and_survive_a_panic() {
    let shutdown = Shutdown::new();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let hook = |name: &'static str| {
        let ran = Arc::clone(&ran);
        move || ran.lock().expect("lock").push(name)
    };
    let _first = shutdown.on_forced_exit(hook("first"));
    drop(shutdown.on_forced_exit(hook("removed")));
    let _broken = shutdown.on_forced_exit(|| panic!("a broken hook"));
    let _last = shutdown.on_forced_exit(hook("last"));
    shutdown.hooks.run();
    assert_eq!(*ran.lock().expect("lock"), ["first", "last"]);
}

/// Running the hooks holds no lock a hook or a dropping guard needs: a
/// hook that drops another hook's guard returns (bounded, so a
/// regression fails instead of hanging).
#[test]
fn a_hook_can_drop_a_guard_while_hooks_run() {
    let shutdown = Shutdown::new();
    let slot = Arc::new(Mutex::new(Some(shutdown.on_forced_exit(|| {}))));
    let held = Arc::clone(&slot);
    // Never dropped: on a regression its drop would wait on the stuck
    // run and hang the test instead of failing it.
    let _dropper = std::mem::ManuallyDrop::new(
        shutdown.on_forced_exit(move || drop(held.lock().expect("lock").take())),
    );
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        shutdown.hooks.run();
        let _ = done.send(());
    });
    assert!(
        finished
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_ok(),
        "running the hooks deadlocked"
    );
    std::assert_matches!(*slot.lock().expect("lock"), None);
}

/// The hooks run on their own thread before the ending: working ones
/// finish, and one that blocks is abandoned at the deadline.
#[test]
fn hooks_run_within_the_deadline_and_a_blocking_one_is_left() {
    let shutdown = Shutdown::new();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&ran);
    let _first = shutdown.on_forced_exit(move || seen.lock().expect("lock").push("first"));
    let (release, blocked) = mpsc::channel::<()>();
    let _stuck = shutdown.on_forced_exit(move || {
        let _ = blocked.recv();
    });
    let start = std::time::Instant::now();
    Arc::clone(&shutdown.hooks).run_within(Duration::from_millis(100));
    let waited = start.elapsed();
    assert_eq!(*ran.lock().expect("lock"), ["first"]);
    assert!(
        waited >= Duration::from_millis(100) && waited < Duration::from_secs(5),
        "{waited:?}"
    );
    drop(release);
    let quick = Shutdown::new();
    let start = std::time::Instant::now();
    Arc::clone(&quick.hooks).run_within(Duration::from_secs(5));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

/// A command's own request isn't an interruption; a signal is.
#[test]
fn only_signals_count_as_interrupted() {
    let by_command = Shutdown::new();
    let _ = by_command.request(3);
    assert!(!by_command.interrupted());
    let by_signal = Shutdown::new();
    by_signal.signalled(signal_hook::consts::SIGINT);
    assert!(by_signal.interrupted());
    assert_eq!(by_signal.requested(), Some(130));
}
