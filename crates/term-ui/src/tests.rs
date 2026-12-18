use super::*;

fn switches() -> (bool, bool) {
    (console::colors_enabled(), console::colors_enabled_stderr())
}

/// Puts console's switches and anstream's choice back as they were
/// when it was made, when it drops: at the end, or as a failing
/// assert unwinds.
struct PutBack {
    switches: (bool, bool),
    choice: ColorChoice,
}

impl PutBack {
    fn now() -> Self {
        Self {
            switches: switches(),
            choice: ColorChoice::global(),
        }
    }
}

impl Drop for PutBack {
    fn drop(&mut self) {
        console::set_colors_enabled(self.switches.0);
        console::set_colors_enabled_stderr(self.switches.1);
        self.choice.write_global();
    }
}

// anstream's choice and console's switches are process-wide, so one
// test walks every case.
#[test]
fn console_and_colour_on_follow_the_choice_and_profile() {
    // The run's own state, back when the test ends.
    let _run = PutBack::now();
    // A known state the cases change, which the guard must put back.
    console::set_colors_enabled(true);
    console::set_colors_enabled_stderr(false);
    ColorChoice::AlwaysAnsi.write_global();
    let before = (switches(), ColorChoice::global());
    let cases_put_back = PutBack::now();
    let cases = [
        (ColorChoice::Never, Profile::TrueColor, false),
        (ColorChoice::Always, Profile::TrueColor, true),
        (ColorChoice::AlwaysAnsi, Profile::Ansi, true),
        (ColorChoice::Always, Profile::Ascii, false),
    ];
    for (choice, profile, on) in cases {
        choice.write_global();
        follow_colour_choice(profile);
        assert_eq!(switches(), (on, on), "{choice:?} {profile:?}");
        let wanted = choice != ColorChoice::Never;
        assert_eq!(
            (colour_on(Stream::Stdout), colour_on(Stream::Stderr)),
            (wanted, wanted),
            "{choice:?}"
        );
    }
    ColorChoice::Auto.write_global();
    // Each stream on its own choice (injected: the global is shared).
    let mixed = [
        (
            ColorChoice::Always,
            ColorChoice::Never,
            Profile::TrueColor,
            (true, false),
        ),
        (
            ColorChoice::Never,
            ColorChoice::AlwaysAnsi,
            Profile::Ansi256,
            (false, true),
        ),
        (
            ColorChoice::Always,
            ColorChoice::Always,
            Profile::Ascii,
            (false, false),
        ),
    ];
    for (stdout, stderr, profile, wanted) in mixed {
        set_console_switches(stdout, stderr, profile);
        assert_eq!(switches(), wanted, "{stdout:?} {stderr:?} {profile:?}");
    }
    drop(cases_put_back);
    assert_eq!((switches(), ColorChoice::global()), before, "put back");
}
