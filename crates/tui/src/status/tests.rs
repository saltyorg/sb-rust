use sb_host::systemd::Timer;

use super::*;

/// 2026-11-13 10:00:00 UTC.
fn now() -> Timestamp {
    "2026-11-13T10:00:00Z".parse().expect("a time")
}

/// `secs` before [`now`].
fn before(secs: i64) -> Timestamp {
    now() - jiff::SignedDuration::from_secs(secs)
}

fn service(active: &str, sub: &str) -> Service {
    Service {
        name: "app".into(),
        active: active.into(),
        sub: sub.into(),
        unit_file_state: Some("enabled".into()),
        active_enter: None,
        state_change: None,
        timer: None,
    }
}

fn timer(next: Option<Timestamp>) -> Timer {
    Timer {
        active: "active".into(),
        sub: "waiting".into(),
        next,
    }
}

/// The symbol, text, role and attention of `service` at [`now`].
fn shown(service: &Service) -> (char, String, Role, bool) {
    let s = service_status(service, now());
    (s.symbol, s.text, s.role, s.attention)
}

fn row(symbol: char, text: &str, role: Role, attention: bool) -> (char, String, Role, bool) {
    (symbol, text.to_owned(), role, attention)
}

#[test]
fn a_failed_unit_says_how_long_ago_from_its_state_change() {
    let mut s = service("failed", "failed");
    s.state_change = Some(before(2 * 3600 + 5 * 60));
    // The running time's timestamp isn't the failure's.
    s.active_enter = Some(before(9 * 3600));
    assert_eq!(shown(&s), row('✗', "failed 2h 5m ago", Role::Problem, true));
}

#[test]
fn a_failed_unit_without_a_time_says_failed() {
    assert_eq!(
        shown(&service("failed", "failed")),
        row('✗', "failed", Role::Problem, true)
    );
}

#[test]
fn auto_restart_is_restarting_whatever_the_active_state() {
    for active in ["activating", "active", "deactivating"] {
        assert_eq!(
            shown(&service(active, "auto-restart")),
            row('↻', "restarting", Role::Problem, true),
            "{active}"
        );
    }
}

#[test]
fn a_running_unit_shows_how_long_it_has_run() {
    let mut s = service("active", "running");
    s.active_enter = Some(before(2 * 86_400 + 3 * 3600));
    s.state_change = Some(before(60));
    assert_eq!(shown(&s), row('✓', "running · 2d 3h", Role::Ok, false));
}

#[test]
fn a_running_unit_without_a_time_says_running() {
    assert_eq!(
        shown(&service("active", "running")),
        row('✓', "running", Role::Ok, false)
    );
}

#[test]
fn an_active_exited_unit_is_finished() {
    assert_eq!(
        shown(&service("active", "exited")),
        row('✓', "finished", Role::Ok, false)
    );
}

#[test]
fn another_active_sub_state_is_shown_as_it_is() {
    assert_eq!(
        shown(&service("active", "listening")),
        row('✓', "listening", Role::Ok, false)
    );
}

#[test]
fn activating_and_deactivating_are_starting_and_stopping() {
    assert_eq!(
        shown(&service("activating", "start")),
        row('◌', "starting", Role::Warn, false)
    );
    assert_eq!(
        shown(&service("deactivating", "stop-sigterm")),
        row('◌', "stopping", Role::Warn, false)
    );
}

/// The spec's role, Warn, where proto-logs had Problem.
#[test]
fn a_disabled_inactive_unit_without_a_timer_run_is_a_leftover() {
    let mut s = service("inactive", "dead");
    s.unit_file_state = Some("disabled".into());
    let leftover = row('!', "disabled · not cleaned up", Role::Warn, true);
    assert_eq!(shown(&s), leftover);
    // A timer with no run due doesn't schedule it.
    s.timer = Some(timer(None));
    assert_eq!(shown(&s), leftover);
}

#[test]
fn an_inactive_unit_with_a_timer_run_is_scheduled() {
    let mut s = service("inactive", "dead");
    s.timer = Some(timer(Some(now() + jiff::SignedDuration::from_hours(3))));
    let scheduled = row('✓', "scheduled · next run in 3h", Role::Ok, false);
    assert_eq!(shown(&s), scheduled);
    // A disabled unit run by its timer isn't a leftover.
    s.unit_file_state = Some("disabled".into());
    assert_eq!(shown(&s), scheduled);
}

#[test]
fn a_timer_run_already_due_is_soon() {
    let mut s = service("inactive", "dead");
    s.timer = Some(timer(Some(now())));
    assert_eq!(
        shown(&s),
        row('✓', "scheduled · next run soon", Role::Ok, false)
    );
}

#[test]
fn an_inactive_unit_otherwise_is_stopped() {
    let mut s = service("inactive", "dead");
    assert_eq!(shown(&s), row('○', "stopped", Role::Idle, false));
    s.unit_file_state = None;
    assert_eq!(shown(&s), row('○', "stopped", Role::Idle, false));
    s.unit_file_state = Some("static".into());
    assert_eq!(shown(&s), row('○', "stopped", Role::Idle, false));
}

#[test]
fn any_other_active_state_is_shown_as_it_is() {
    assert_eq!(
        shown(&service("reloading", "reload")),
        row('◌', "reloading", Role::Warn, false)
    );
    assert_eq!(
        shown(&service("maintenance", "clean")),
        row('◌', "maintenance", Role::Warn, false)
    );
}

/// A clock moved back: the time ahead of now counts as zero.
#[test]
fn a_time_ahead_of_now_counts_as_zero() {
    let mut s = service("failed", "failed");
    s.state_change = Some(now() + jiff::SignedDuration::from_secs(30));
    assert_eq!(shown(&s).1, "failed 0s ago");
    let mut s = service("active", "running");
    s.active_enter = Some(now() + jiff::SignedDuration::from_secs(30));
    assert_eq!(shown(&s).1, "running · 0s");
}
