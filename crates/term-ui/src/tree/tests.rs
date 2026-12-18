use super::*;

use sb_cli_core::theme::{Palette, Profile};

/// A step's time: tenths under a minute, cut rather than rounded, so
/// it never reads `60.0s`; from a minute, whole units as sb-go's
/// `FormatDuration` (term-ui decision 13).
#[test]
fn times_show_tenths_under_a_minute() {
    let cases = [
        (Duration::ZERO, "0.0s"),
        (Duration::from_millis(99), "0.0s"),
        (Duration::from_millis(300), "0.3s"),
        (Duration::from_millis(4_790), "4.7s"),
        (Duration::from_millis(59_999), "59.9s"),
        (Duration::from_secs(60), "1m"),
        (Duration::from_millis(62_900), "1m 2s"),
        (Duration::from_secs(3_599), "59m 59s"),
        (Duration::from_hours(1), "1h"),
        (Duration::from_mins(63), "1h 3m"),
        (Duration::from_secs(86_399), "23h 59m"),
        (Duration::from_hours(24), "1d"),
        (Duration::from_hours(26), "1d 2h"),
        (Duration::from_hours(72), "3d"),
    ];
    for (elapsed, shown) in cases {
        assert_eq!(time(elapsed), shown, "{elapsed:?}");
    }
}

fn plain() -> Theme {
    Theme::resolve(&Palette::default(), Profile::Ascii)
}

fn draw(theme: &Theme, now: Instant) -> Draw<'_> {
    Draw {
        theme,
        colour: false,
        width: 100,
        rows: 30,
        frame: 0,
        now,
    }
}

fn secs(start: Instant, s: u64) -> Instant {
    start + Duration::from_secs(s)
}

/// The tree validate-config draws when Ctrl-C stops its checks.
fn interrupted_checks(t0: Instant) -> Tree {
    let mut tree = Tree::default();
    let all = tree.add(
        None,
        Labels::new(
            "Validating Saltbox configuration",
            "Saltbox configuration validated",
        ),
        t0,
    );
    let accounts = tree.add(
        Some(all),
        Labels::new("Validating accounts.yml", "Validated accounts.yml"),
        t0,
    );
    let cf = tree.add(
        Some(accounts),
        Labels::new(
            "Validating Cloudflare API credentials",
            "Cloudflare API credentials validated",
        ),
        t0,
    );
    let hub = tree.add(
        Some(accounts),
        Labels::new(
            "Validating Docker Hub credentials",
            "Docker Hub credentials validated",
        ),
        t0,
    );
    tree.finish(hub, Status::Done, t0);
    for id in [cf, accounts, all] {
        tree.finish(id, Status::Interrupted, secs(t0, 12));
    }
    tree.end();
    tree
}

/// No label is cut while the screen has room: the time column moves
/// right as far as the tree's longest line needs (the maintainer's
/// choice at config Checkpoint B), still one column.
#[test]
fn the_time_column_fits_the_tree() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = interrupted_checks(t0);
    let d = draw(&theme, secs(t0, 13));
    let printed = tree.take_printable(&d).join("\n");
    insta::assert_snapshot!(printed, @r"
        ╰── ✗ Validating Saltbox configuration                interrupted · 12.0s
            ╰── ✗ Validating accounts.yml                     interrupted · 12.0s
                ├── ✗ Validating Cloudflare API credentials   interrupted · 12.0s
                ╰── ✓ Docker Hub credentials validated                       0.0s
        ");
    assert!(!printed.contains('…'), "{printed}");
    let ends: Vec<usize> = printed.lines().map(width).collect();
    assert!(ends.windows(2).all(|w| w[0] == w[1]), "{printed}");
}

/// Nothing is printed before the run's end (decision 14): a finished
/// step with a long label keeps the live area's column right, and
/// at the end every line is printed in that one column.
#[test]
fn the_tree_prints_once_at_the_end_in_one_column() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let long = tree.add(
        None,
        Labels::new(
            "Validating a step whose label is far longer than the usual column",
            "done",
        ),
        t0,
    );
    tree.finish(long, Status::Interrupted, secs(t0, 1));
    let short = tree.add(None, Labels::new("Short", "short done"), t0);
    let d = draw(&theme, secs(t0, 2));
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    let live = tree.live(&d);
    assert_eq!(live.len(), 2, "{live:?}");
    assert_eq!(width(&live[0]), width(&live[1]), "{live:?}");
    assert!(width(&live[0]) > COLUMN, "{live:?}");
    tree.finish(short, Status::Done, secs(t0, 2));
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    tree.end();
    let printed = tree.take_printable(&d);
    assert_eq!(printed.len(), 2, "{printed:?}");
    assert!(
        printed.iter().all(|l| width(l) == width(&live[0])),
        "{printed:?}"
    );
}

/// The regression the maintainer saw (2026-11-18, a real `sb update`):
/// a short step finished first, then a later step with a long label.
/// The short step used to be printed at 66 and the rest at 71; now
/// the tree is printed at the end, every time in one column.
#[test]
fn a_late_long_label_moves_the_whole_trees_column() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let apt = tree.add(
        None,
        Labels::new("Updating apt package cache", "Updated apt package cache"),
        t0,
    );
    tree.finish(apt, Status::Done, secs(t0, 1));
    let saltbox = tree.add(None, Labels::new("Updating Saltbox", "Saltbox updated"), t0);
    let venv = tree.add(
        Some(saltbox),
        Labels::new(
            "Checking the Ansible virtual environment",
            "Ansible virtual environment was already up to date",
        ),
        t0,
    );
    tree.finish(venv, Status::Done, secs(t0, 2));
    tree.finish(saltbox, Status::Done, secs(t0, 3));
    let d = draw(&theme, secs(t0, 3));
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    tree.end();
    let printed = tree.take_printable(&d).join("\n");
    insta::assert_snapshot!(printed, @r"
        ├── ✓ Updated apt package cache                                1.0s
        ╰── ✓ Saltbox updated                                          3.0s
            ╰── ✓ Ansible virtual environment was already up to date   2.0s
        ");
    let ends: Vec<usize> = printed.lines().map(width).collect();
    assert!(ends.windows(2).all(|w| w[0] == w[1]), "{printed}");
    assert!(ends[0] > COLUMN, "{printed}");
}

/// A live step's line pushes the column right as its time grows, and
/// the column stays when its label shrinks (a short done label), so
/// the live area never jumps left, even before anything is printed.
#[test]
fn the_live_column_grows_and_stays() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let label = "Downloading and verifying a large archive from the mirror";
    let step = tree.add(None, Labels::new(label, "archive ready"), t0);
    let at = |s: u64, frame: usize| Draw {
        frame,
        ..draw(&theme, secs(t0, s))
    };
    let width_at = |tree: &mut Tree, d: &Draw| {
        assert_eq!(tree.take_printable(d), [] as [String; 0]);
        width(&tree.live(d)[0])
    };
    let nine = width_at(&mut tree, &at(9, 0));
    assert!(nine > COLUMN);
    // Spinner frames are all one column wide.
    assert_eq!(width_at(&mut tree, &at(9, 3)), nine);
    let ten = width_at(&mut tree, &at(10, 0));
    assert_eq!(ten, nine + 1);
    tree.finish(step, Status::Done, secs(t0, 10));
    assert_eq!(width_at(&mut tree, &at(11, 0)), ten);
}

/// A screen narrower than the tree still cuts labels with `…`, and
/// nothing is wider than the screen.
#[test]
fn a_narrow_screen_still_cuts_labels() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = interrupted_checks(t0);
    let d = Draw {
        width: 50,
        ..draw(&theme, secs(t0, 13))
    };
    let printed = tree.take_printable(&d);
    assert!(printed.iter().any(|l| l.contains('…')), "{printed:?}");
    assert!(printed.iter().all(|l| width(l) <= 50), "{printed:?}");
}

/// The spike's tour, ended: the reviewed tree, line for line.
#[test]
fn a_finished_run_draws_the_reviewed_tree() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let read = tree.add(
        None,
        Labels::new("Reading accounts.yml", "accounts.yml read"),
        t0,
    );
    tree.notice(read, false, "3 accounts");
    tree.finish(read, Status::Done, secs(t0, 1));
    let check = tree.add(
        None,
        Labels::new("Checking settings.yml", "settings.yml checked"),
        t0,
    );
    tree.notice(check, true, "unknown key: downloads.extra");
    tree.finish(check, Status::Done, secs(t0, 1));
    let creds = tree.add(
        None,
        Labels::new("Checking credentials", "credentials valid"),
        t0,
    );
    let cf = tree.add(
        Some(creds),
        Labels::new("Checking Cloudflare token", "Cloudflare token valid"),
        t0,
    );
    let hub = tree.add(
        Some(creds),
        Labels::new("Checking Docker Hub login", "Docker Hub login valid"),
        t0,
    );
    tree.finish(hub, Status::Done, secs(t0, 1));
    tree.finish(cf, Status::Done, secs(t0, 2));
    tree.finish(creds, Status::Done, secs(t0, 2));
    let report = tree.add(None, Labels::new("Writing report", "report written"), t0);
    tree.finish(report, Status::Done, t0);
    tree.end();
    let d = draw(&theme, secs(t0, 3));
    let printed = tree.take_printable(&d).join("\n");
    insta::assert_snapshot!(printed, @r"
        ├── ✓ accounts.yml read                                       1.0s
        │   › 3 accounts
        ├── ✓ settings.yml checked                                    1.0s
        │   ! unknown key: downloads.extra
        ├── ✓ credentials valid                                       2.0s
        │   ├── ✓ Cloudflare token valid                              2.0s
        │   ╰── ✓ Docker Hub login valid                              1.0s
        ╰── ✓ report written                                          0.0s
        ");
    assert_eq!(tree.live(&d), [] as [String; 0]);
}

/// While a step runs, finished ones above it are printed, the newest
/// finished one stays live until its place is known, and the running
/// one shows its spinner and output tail.
#[test]
fn the_newest_finished_step_stays_live_until_its_place_is_known() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let read = tree.add(
        None,
        Labels::new("Reading accounts.yml", "accounts.yml read"),
        t0,
    );
    tree.finish(read, Status::Done, secs(t0, 1));
    let d = draw(&theme, secs(t0, 1));
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    assert_eq!(tree.live(&d).len(), 1, "the finished step waits");
    let check = tree.add(
        None,
        Labels::new("Checking settings.yml", "settings.yml checked"),
        t0,
    );
    tree.output(check, "checking item 1 of 11");
    tree.output(check, "checking item 2 of 11");
    let d = draw(&theme, secs(t0, 2));
    // Nothing is printed before the run's end (decision 14); live, the
    // finished step's place is known once the next one started.
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ✓ accounts.yml read                                       1.0s
        ├── ⠋ Checking settings.yml                                   2.0s
        │   checking item 1 of 11
        │   checking item 2 of 11
        ");
}

/// Endings other than done: ✗ with the failure label, or the running
/// label with why after it, in the time column.
#[test]
fn other_endings_say_why_in_the_time_column() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let failed = tree.add(
        None,
        Labels::new("Pulling", "pulled").failure("pull failed"),
        t0,
    );
    tree.output(failed, "error: timeout");
    tree.finish(failed, Status::Failed, secs(t0, 4));
    for status in [Status::Interrupted, Status::Stopped, Status::SubStepFailed] {
        let id = tree.add(None, Labels::new("Starting", "started"), t0);
        tree.finish(id, status, secs(t0, 1));
    }
    tree.end();
    let printed = tree.take_printable(&draw(&theme, secs(t0, 5))).join("\n");
    insta::assert_snapshot!(printed, @r"
        ├── ✗ pull failed                                             4.0s
        │   error: timeout
        ├── ✗ Starting                                  interrupted · 1.0s
        ├── ✗ Starting                                      stopped · 1.0s
        ╰── ✗ Starting                              sub-step failed · 1.0s
        ");
}

/// In the live area a step shows its newest 8 notices under a count of
/// the earlier ones, so many warnings can't outgrow the screen; the
/// finished tree keeps them all.
#[test]
fn live_notices_are_capped_and_printed_in_full() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Checking", "checked"), t0);
    for n in 0..12 {
        tree.notice(id, true, format!("warning {n}"));
    }
    let mut d = draw(&theme, t0);
    d.rows = 40;
    let live = tree.live(&d);
    assert_eq!(live.len(), 1 + 1 + TAIL, "{live:#?}");
    assert_eq!(live[1], "│   … 4 earlier");
    assert_eq!(live[2], "│   ! warning 4");
    // A small screen shows fewer: a quarter of its rows.
    d.rows = 12;
    assert_eq!(tree.live(&d).len(), 1 + 1 + 3);
    tree.finish(id, Status::Done, t0);
    tree.end();
    let printed = tree.take_printable(&d);
    assert_eq!(printed.len(), 1 + 12);
    assert_eq!(printed[1], "    ! warning 0");
}

/// A notice wider than the screen is cut with `…` too.
#[test]
fn wide_notices_are_cut() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Pulling", "pulled"), t0);
    tree.notice(id, true, "w".repeat(200));
    let mut d = draw(&theme, t0);
    d.width = 40;
    assert_eq!(tree.live(&d)[1], format!("│   ! {}…", "w".repeat(33)));
}

/// Text that exactly fills its room isn't cut; no room gives nothing.
#[test]
fn cut_keeps_what_fits() {
    assert_eq!(cut("abc", 3), "abc");
    assert_eq!(cut("abcd", 3), "ab…");
    assert_eq!(cut("abc", 0), "");
}

/// An output line wider than the screen is cut with `…`.
#[test]
fn wide_output_lines_are_cut() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Pulling", "pulled"), t0);
    tree.output(id, "x".repeat(200));
    let mut d = draw(&theme, t0);
    d.width = 40;
    let live = tree.live(&d);
    assert_eq!(live[1], format!("│   {}…", "x".repeat(35)));
}

/// A failed child's reason comes before the step's time (`exit 3 ·
/// 3.0s`), in the time column like "interrupted".
#[test]
fn a_failed_childs_reason_comes_before_its_time() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Checking", "checked"), t0);
    tree.set_error(
        id,
        vec!["systemctl is-active [ARG] exited with code 3".into()],
    );
    tree.set_reason(id, Some("exit 3".into()));
    tree.finish(id, Status::Failed, secs(t0, 3));
    tree.end();
    let printed = tree.take_printable(&draw(&theme, secs(t0, 3))).join("\n");
    insta::assert_snapshot!(printed, @r"
        ╰── ✗ Checking                                       exit 3 · 3.0s
            systemctl is-active [ARG] exited with code 3
        ");
}

/// A failed step shows its error, every line, its last 10 output lines
/// and where the full output is (the failure block); without a log, no
/// pointer.
#[test]
fn a_failed_step_shows_the_failure_block() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    tree.set_pointer(Some("/var/log/sb/sb.log (run 1a2b)".into()));
    let id = tree.add(
        None,
        Labels::new("Pulling", "pulled").failure("pull failed"),
        t0,
    );
    for n in 0..12 {
        tree.output(id, format!("line {n}"));
    }
    tree.set_error(id, vec!["pull failed: timeout".into(), "after 30s".into()]);
    tree.finish(id, Status::Failed, secs(t0, 3));
    tree.end();
    let printed = tree.take_printable(&draw(&theme, secs(t0, 3))).join("\n");
    insta::assert_snapshot!(printed, @r"
        ╰── ✗ pull failed                                             3.0s
            pull failed: timeout
            after 30s
            line 2
            line 3
            line 4
            line 5
            line 6
            line 7
            line 8
            line 9
            line 10
            line 11
            ╰── details: /var/log/sb/sb.log (run 1a2b)
        ");
    // Live, a long pointer is cut to the screen; printed, it is whole.
    let mut live = Tree::default();
    live.set_pointer(Some(
        "/a/very/long/path/to/the/log/sb.log (run 1a2b)".into(),
    ));
    let id = live.add(None, Labels::new("Pulling", "pulled"), t0);
    live.set_error(id, vec!["timeout".into()]);
    live.finish(id, Status::Failed, t0);
    let mut narrow = draw(&theme, t0);
    narrow.width = 30;
    let pointer = live.live(&narrow).pop().unwrap_or_default();
    assert!(
        pointer.ends_with('…') && width(&pointer) <= 30,
        "{pointer:?}"
    );
    live.end();
    let printed = live.take_printable(&narrow);
    assert!(
        printed.iter().any(|l| l.ends_with("(run 1a2b)")),
        "{printed:?}"
    );
    let mut again = Tree::default();
    let id = again.add(None, Labels::new("Pulling", "pulled"), t0);
    again.set_error(id, vec!["timeout".into()]);
    again.finish(id, Status::Failed, t0);
    again.end();
    let printed = again.take_printable(&draw(&theme, t0));
    assert!(
        !printed.iter().any(|l| l.contains("details:")),
        "{printed:?}"
    );
}

/// In the finished tree a notice, an error line, a kept output line
/// and the pointer longer than the screen wrap inside the tree, at
/// words: each continuation row carries the guide lines and indent of
/// the line it continues (a notice's under its text, past the mark),
/// and no row is wider than the screen (ui-L4, plan decision 35).
#[test]
fn the_finished_tree_wraps_long_lines_inside_the_tree() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    tree.set_pointer(Some(
        "/var/log/sb/a-long-folder-name/for-the-run-logs/sb.log (run 1a2b)".into(),
    ));
    let all = tree.add(None, Labels::new("Setting up", "set up"), t0);
    let settings = tree.add(Some(all), Labels::new("Checking", "checked"), t0);
    tree.notice(
        settings,
        false,
        "downloads.path is /mnt/unionfs/downloads, which is on the merged mount rather than a local disk",
    );
    tree.notice(
        settings,
        true,
        "unknown key: downloads.extra_options_for_the_torrent_client (ignored; see the settings reference)",
    );
    tree.finish(settings, Status::Done, t0);
    let pull = tree.add(
        Some(all),
        Labels::new("Pulling", "pulled").failure("pull failed"),
        t0,
    );
    tree.output(pull, "Pulling ghcr.io/hotio/plex:release");
    tree.output(
        pull,
        "Error response from daemon: Head \"https://ghcr.io/v2/hotio/plex/manifests/release\": denied: denied",
    );
    tree.set_error(
        pull,
        vec!["docker pull ghcr.io/hotio/plex:release exited with code 1 after three attempts to reach the registry".into()],
    );
    tree.finish(pull, Status::Failed, t0);
    tree.finish(all, Status::SubStepFailed, t0);
    tree.end();
    let mut d = draw(&theme, t0);
    d.width = 80;
    let printed = tree.take_printable(&d);
    assert!(printed.iter().all(|l| width(l) <= 80), "{printed:#?}");
    insta::assert_snapshot!(printed.join("\n"), @r#"
        ╰── ✗ Setting up                            sub-step failed · 0.0s
            ├── ✓ checked                                             0.0s
            │   › downloads.path is /mnt/unionfs/downloads, which is on the merged mount
            │     rather than a local disk
            │   ! unknown key: downloads.extra_options_for_the_torrent_client (ignored;
            │     see the settings reference)
            ╰── ✗ pull failed                                         0.0s
                docker pull ghcr.io/hotio/plex:release exited with code 1 after three
                attempts to reach the registry
                Pulling ghcr.io/hotio/plex:release
                Error response from daemon: Head
                "https://ghcr.io/v2/hotio/plex/manifests/release": denied: denied
                ╰── details: /var/log/sb/a-long-folder-name/for-the-run-logs/sb.log (run
                    1a2b)
        "#);
}

/// A kept line's own indent and a blank kept line stay in the finished
/// tree; a child's colour across a break is closed and reopened on
/// each row; a narrow screen wraps within it; live, the same line is
/// still cut (ui-L4).
#[test]
fn wrapped_kept_lines_keep_indent_blank_lines_and_colour() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(
        None,
        Labels::new("Running", "ran").failure("run failed"),
        t0,
    );
    tree.output(id, "    ^ here");
    tree.output(id, "");
    tree.output(
        id,
        "\x1b[31mred words that run on past the narrow screen\x1b[0m",
    );
    tree.set_error(id, vec!["failed".into()]);
    let mut d = draw(&theme, t0);
    d.colour = true;
    d.width = 36;
    let live = tree.live(&d);
    assert!(
        live.iter()
            .any(|l| console::strip_ansi_codes(l).ends_with('…')),
        "{live:#?}"
    );
    tree.finish(id, Status::Failed, t0);
    tree.end();
    let printed = tree.take_printable(&d);
    assert!(printed.iter().all(|l| width(l) <= 36), "{printed:#?}");
    let plain: Vec<String> = printed
        .iter()
        .map(|l| console::strip_ansi_codes(l).into_owned())
        .collect();
    assert!(plain.contains(&"        ^ here".to_owned()), "{plain:#?}");
    assert!(plain.contains(&"    ".to_owned()), "{plain:#?}");
    let red: Vec<&String> = printed.iter().filter(|l| l.contains("\x1b[31m")).collect();
    assert!(red.len() >= 2, "{printed:#?}");
    assert!(
        red.iter().all(|l| l.matches("\x1b[31m").count() == 1),
        "{red:#?}"
    );
}

/// A kept line a child left in a colour, through the runner's lines:
/// on the screen its colour stays on its own text, and the next row's
/// guide lines start uncoloured.
#[test]
fn a_colour_left_on_stays_off_the_next_rows_guides() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(
        None,
        Labels::new("Running", "ran").failure("run failed"),
        t0,
    );
    for text in ["\x1b[41mone\x1b[0m\n\x1b[41mtwo", "plain"] {
        for line in crate::runner::lines(text, true) {
            tree.output(id, line);
        }
    }
    tree.set_error(id, vec!["failed".into()]);
    tree.finish(id, Status::Failed, t0);
    tree.end();
    let mut d = draw(&theme, t0);
    d.colour = true;
    let printed = tree.take_printable(&d);
    let mut screen = vt100::Parser::new(crate::block::nonzero(30), crate::block::nonzero(100), 0);
    screen.process(printed.join("\r\n").as_bytes());
    let screen = screen.screen();
    let row_of = |text: &str| {
        (0..30)
            .find(|&row| screen.contents_between(row, 0, row, 100).contains(text))
            .unwrap_or_else(|| panic!("no {text:?} in {printed:#?}"))
    };
    let column_of = |row: u16, text: &str| {
        let line = screen.contents_between(row, 0, row, 100);
        u16::try_from(line[..line.find(text).expect("on the row")].chars().count())
            .expect("a column")
    };
    let red = vt100::Color::Idx(1);
    let two = row_of("two");
    assert_eq!(
        screen
            .cell(two, column_of(two, "two"))
            .expect("a cell")
            .bgcolor(),
        red
    );
    let plain = row_of("plain");
    assert_eq!(plain, two + 1, "{printed:#?}");
    for column in 0..=column_of(plain, "plain") {
        let cell = screen.cell(plain, column).expect("a cell");
        assert_eq!(
            cell.bgcolor(),
            vt100::Color::Default,
            "column {column}: {printed:#?}"
        );
    }
}

/// Two columns of room wrap a finished kept line; less cuts it, and
/// no room leaves its row empty (ui-L4).
#[test]
fn a_finished_line_wraps_from_two_columns_of_room() {
    let theme = plain();
    let t0 = Instant::now();
    let kept = |screen: usize| {
        let mut tree = Tree::default();
        let id = tree.add(None, Labels::new("Pulling", "pulled"), t0);
        tree.output(id, "abcd");
        tree.finish(id, Status::Interrupted, t0);
        tree.end();
        let mut d = draw(&theme, t0);
        d.width = screen;
        tree.take_printable(&d)[1..].to_vec()
    };
    // The lead is four columns wide.
    assert_eq!(kept(6), ["    ab", "    cd"]);
    assert_eq!(kept(5), ["    …"]);
    assert_eq!(kept(4), ["    "]);
}

/// An interrupted step keeps its last lines in the finished tree.
#[test]
fn an_interrupted_step_keeps_its_last_lines() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Pulling", "pulled"), t0);
    tree.output(id, "layer 3 of 7");
    tree.finish(id, Status::Interrupted, t0);
    tree.end();
    let printed = tree.take_printable(&draw(&theme, t0));
    assert_eq!(printed.last().map(String::as_str), Some("    layer 3 of 7"));
}

/// The running step's live time follows the same rule, and `59.9s`,
/// the widest time under a minute, ends in the same column as `0.3s`,
/// beside a label as long as one that fit beside `59s` at column 64
/// (54 columns, the spinner and its space included).
#[test]
fn a_live_time_shows_tenths_in_its_column() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let running = "x".repeat(52);
    let _id = tree.add(None, Labels::new(running.as_str(), "done"), t0);
    let at = |millis| draw(&theme, t0 + Duration::from_millis(millis));
    let [early] = &tree.live(&at(300))[..] else {
        panic!("one live row");
    };
    let [late] = &tree.live(&at(59_990))[..] else {
        panic!("one live row");
    };
    assert_eq!(early, &format!("├── ⠋ {running}    0.3s"));
    assert_eq!(late, &format!("├── ⠋ {running}   59.9s"));
    assert_eq!(width(early), COLUMN);
    assert_eq!(width(late), COLUMN);
}

/// A step ends once: a later ending doesn't change it.
#[test]
fn a_step_ends_once() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("A", "a"), t0);
    tree.finish(id, Status::Done, secs(t0, 1));
    tree.finish(id, Status::Failed, secs(t0, 9));
    tree.end();
    let printed = tree.take_printable(&draw(&theme, secs(t0, 9)));
    assert_eq!(printed[0], format!("╰── ✓ a{}1.0s", " ".repeat(55)));
}

/// A label that exactly fills the room before the time isn't cut.
#[test]
fn a_label_that_just_fits_is_whole() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    // 66 columns: the branch (4), the label, the gap (3) and "1.0s" (4).
    let label = format!("✓ {}", "x".repeat(53));
    let id = tree.add(None, Labels::new("x", &label[4..]), t0);
    tree.finish(id, Status::Done, secs(t0, 1));
    tree.end();
    let printed = tree.take_printable(&draw(&theme, secs(t0, 1)));
    assert_eq!(printed[0], format!("╰── {label}   1.0s"));
    assert_eq!(width(&printed[0]), COLUMN);
}

/// A screen too narrow even for a step's branch and time cuts the
/// whole line to the screen, at any depth: no line wraps.
#[test]
fn no_line_is_wider_than_the_screen() {
    let theme = plain();
    let t0 = Instant::now();
    let interrupted = || {
        let mut tree = Tree::default();
        let top = tree.add(None, Labels::new("Pulling images", "images pulled"), t0);
        let deep = tree.add(Some(top), Labels::new("Pulling plex", "plex pulled"), t0);
        tree.finish(deep, Status::Interrupted, secs(t0, 12));
        tree.finish(top, Status::Interrupted, secs(t0, 12));
        tree.end();
        tree
    };
    for screen in [10, 18, 21, 22, 23, 24] {
        let d = Draw {
            width: screen,
            ..draw(&theme, secs(t0, 12))
        };
        let printed = interrupted().take_printable(&d);
        assert_eq!(printed.len(), 2, "{screen}");
        for line in printed {
            assert!(width(&line) <= screen, "{screen}: {line:?}");
        }
    }
}

/// One column more than the room cuts the label, and the gap stays.
#[test]
fn a_label_one_column_too_long_is_cut_before_the_gap() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("x", "x".repeat(54)), t0);
    tree.finish(id, Status::Done, secs(t0, 1));
    tree.end();
    let d = Draw {
        width: COLUMN,
        ..draw(&theme, secs(t0, 1))
    };
    let printed = tree.take_printable(&d);
    assert_eq!(printed[0], format!("╰── ✓ {}…   1.0s", "x".repeat(52)));
    assert_eq!(width(&printed[0]), COLUMN);
}

/// A screen too narrow for the whole gap shrinks it, here to the one
/// column left, so the line still fits.
#[test]
fn a_narrow_screen_shrinks_the_gap() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Pulling images", "images pulled"), t0);
    tree.finish(id, Status::Interrupted, secs(t0, 12));
    tree.end();
    // The branch (4) and "interrupted · 12.0s" (19) leave one column:
    // a one-space gap, no label.
    let d = Draw {
        width: 24,
        ..draw(&theme, secs(t0, 12))
    };
    let printed = tree.take_printable(&d);
    assert_eq!(printed[0], "╰──  interrupted · 12.0s");
    assert_eq!(width(&printed[0]), 24);
}

/// A step that ended while a sub-step still runs stays live, even once
/// a later sibling shows where it sits.
#[test]
fn a_step_waits_for_its_sub_steps() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let parent = tree.add(None, Labels::new("Parent", "parent done"), t0);
    let _child = tree.add(Some(parent), Labels::new("Child", "child done"), t0);
    tree.finish(parent, Status::Done, t0);
    let _next = tree.add(None, Labels::new("Next", "next done"), t0);
    let d = draw(&theme, t0);
    assert_eq!(tree.take_printable(&d), [] as [String; 0]);
    assert_eq!(tree.live(&d).len(), 3);
}

/// A label too long for the time column is cut with `…`, and a narrow
/// screen moves the column in.
#[test]
fn long_labels_are_cut_so_times_stay_in_their_column() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(
        None,
        Labels::new("x", "a very long done label ".repeat(4)),
        t0,
    );
    tree.finish(id, Status::Done, secs(t0, 1));
    tree.end();
    let mut d = draw(&theme, secs(t0, 1));
    d.width = 40;
    let printed = tree.take_printable(&d);
    assert_eq!(printed[0], "╰── ✓ a very long done label a v…   1.0s");
    assert_eq!(width(&printed[0]), 40);
}

/// Two running steps with output share half the screen's height.
#[test]
fn running_tails_share_half_the_screen() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let parent = tree.add(None, Labels::new("Checking", "checked"), t0);
    let a = tree.add(Some(parent), Labels::new("A", "a"), t0);
    let b = tree.add(Some(parent), Labels::new("B", "b"), t0);
    for i in 0..TAIL + 2 {
        tree.output(a, format!("a{i}"));
        tree.output(b, format!("b{i}"));
    }
    let mut d = draw(&theme, t0);
    d.rows = 12;
    let live = tree.live(&d);
    let tails = live
        .iter()
        .filter(|l| l.ends_with(char::is_numeric))
        .count();
    assert_eq!(tails, 6, "{live:#?}");
    d.rows = 100;
    let live = tree.live(&d);
    assert!(live.iter().any(|l| l.ends_with("a9")) && !live.iter().any(|l| l.ends_with("a1")));
    assert_eq!(
        live.iter()
            .filter(|l| l.ends_with(char::is_numeric))
            .count(),
        2 * TAIL
    );
}

/// Every colour code the tree writes is of the profile's kind, and
/// `ascii` writes none (success criterion 2).
#[test]
fn tree_colours_follow_the_profile() {
    use crate::style::sgr::{colour_codes, of_kind};
    let t0 = Instant::now();
    for profile in [
        Profile::TrueColor,
        Profile::Ansi256,
        Profile::Ansi,
        Profile::Ascii,
    ] {
        let theme = Theme::resolve(&Palette::default(), profile);
        let mut tree = Tree::default();
        let done = tree.add(None, Labels::new("A", "a"), t0);
        tree.notice(done, false, "info");
        tree.notice(done, true, "warning");
        tree.finish(done, Status::Done, t0);
        for status in [Status::Failed, Status::Interrupted] {
            let id = tree.add(None, Labels::new("B", "b"), t0);
            tree.output(id, "out");
            tree.finish(id, status, t0);
        }
        let running = tree.add(None, Labels::new("C", "c"), t0);
        tree.output(running, "out");
        let mut d = draw(&theme, t0);
        d.colour = true;
        let mut text = tree.take_printable(&d).join("\n");
        text.push_str(&tree.live(&d).join("\n"));
        let codes = colour_codes(&text);
        if profile == Profile::Ascii {
            assert!(!text.contains('\x1b'), "{text:?}");
        } else {
            assert_ne!(codes, [] as [String; 0]);
            assert!(
                codes.iter().all(|c| of_kind(c, profile)),
                "{profile:?}: {codes:?}"
            );
        }
    }
}

/// With colour on, the glyphs are faint, the done mark green, the
/// spinner accent and the time muted.
#[test]
fn colour_follows_the_roles() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let id = tree.add(None, Labels::new("Pulling", "pulled"), t0);
    let mut d = draw(&theme, t0);
    d.colour = true;
    let live = tree.live(&d).join("");
    assert!(
        live.contains(&paint(&theme, Role::Accent, true, "⠋ Pulling")),
        "{live:?}"
    );
    assert!(
        live.contains(&paint(&theme, Role::Faint, true, "├── ")),
        "{live:?}"
    );
    assert!(
        live.contains(&paint(&theme, Role::Muted, true, "0.0s")),
        "{live:?}"
    );
    tree.finish(id, Status::Done, t0);
    tree.end();
    let printed = tree.take_printable(&d).join("");
    assert!(
        printed.contains(&paint(&theme, Role::Ok, true, "✓ pulled")),
        "{printed:?}"
    );
}

/// A step started inside a nested sibling after a later outer sibling
/// is drawn in its subtree, live and printed: tree order, not start
/// order.
#[test]
fn nested_steps_are_drawn_in_tree_order() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let check = tree.add(None, Labels::new("Checking", "checked"), t0);
    let inner = tree.add(Some(check), Labels::new("Inner", "inner done"), t0);
    let outer = tree.add(Some(check), Labels::new("Outer", "outer done"), t0);
    let leaf = tree.add(Some(inner), Labels::new("Leaf", "leaf done"), t0);
    let d = draw(&theme, secs(t0, 1));
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Checking                                                1.0s
        │   ├── ⠋ Inner                                               1.0s
        │   │   ├── ⠋ Leaf                                            1.0s
        │   ├── ⠋ Outer                                               1.0s
        ");
    tree.finish(leaf, Status::Done, secs(t0, 1));
    tree.finish(inner, Status::Done, secs(t0, 1));
    tree.finish(outer, Status::Done, secs(t0, 1));
    tree.finish(check, Status::Done, secs(t0, 1));
    tree.end();
    insta::assert_snapshot!(tree.take_printable(&d).join("\n"), @r"
        ╰── ✓ checked                                                 1.0s
            ├── ✓ inner done                                          1.0s
            │   ╰── ✓ leaf done                                       1.0s
            ╰── ✓ outer done                                          1.0s
        ");
}

/// A running step with 30 finished sub-steps above its running one, as
/// ui-M1 found it: the tree a docker or validate-config run can grow.
fn tall(t0: Instant) -> (Tree, usize, usize) {
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Starting containers", "started"), t0);
    for i in 0..30 {
        let app = tree.add(
            Some(all),
            Labels::new(format!("Starting app{i:02}"), format!("app{i:02} started")),
            t0,
        );
        tree.finish(app, Status::Done, secs(t0, 1));
    }
    let plex = tree.add(Some(all), Labels::new("Starting plex", "plex started"), t0);
    for j in 0..3 {
        tree.output(plex, format!("plex: waiting {j}"));
    }
    (tree, all, plex)
}

/// A live tree taller than the screen collapses its oldest settled
/// lines to "… N finished", so the running step and its output stay
/// in view (ui-M1, hardening plan decision 17); the newest finished
/// steps fill what room is left.
#[test]
fn a_tree_taller_than_the_screen_keeps_the_running_step() {
    let theme = plain();
    let t0 = Instant::now();
    let (tree, _, _) = tall(t0);
    let mut d = draw(&theme, secs(t0, 2));
    d.width = 80;
    d.rows = 12;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Starting containers                                     2.0s
        │   ├── … 24 finished
        │   ├── ✓ app24 started                                       1.0s
        │   ├── ✓ app25 started                                       1.0s
        │   ├── ✓ app26 started                                       1.0s
        │   ├── ✓ app27 started                                       1.0s
        │   ├── ✓ app28 started                                       1.0s
        │   ├── ✓ app29 started                                       1.0s
        │   ├── ⠋ Starting plex                                       2.0s
        │   │   plex: waiting 0
        │   │   plex: waiting 1
        │   │   plex: waiting 2
        ");
    // Without a failure among them, muted as before (Task 57).
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut coloured = draw(&theme, secs(t0, 2));
    coloured.colour = true;
    coloured.rows = 12;
    let live = tree.live(&coloured);
    assert!(
        live.contains(&format!(
            "{}{}",
            coloured.paint(Role::Faint, "│   ├── "),
            coloured.paint(Role::Muted, "… 24 finished")
        )),
        "{live:#?}"
    );
}

/// The live tree follows the screen's height frame by frame: a
/// terminal made shorter while live collapses more, a taller one
/// shows everything again.
#[test]
fn a_resized_screen_collapses_to_its_new_height() {
    let theme = plain();
    let t0 = Instant::now();
    let (tree, _, _) = tall(t0);
    let mut d = draw(&theme, secs(t0, 2));
    d.rows = 40;
    let whole = tree.live(&d);
    assert_eq!(whole.len(), 35, "{whole:#?}");
    assert!(!whole.iter().any(|l| l.contains("finished")), "{whole:#?}");
    for rows in [20, 12, 8, 5] {
        d.rows = rows;
        let live = tree.live(&d);
        assert!(live.len() <= rows, "{rows}: {live:#?}");
        assert!(live[0].contains("Starting containers"), "{live:#?}");
        assert!(
            live.iter().any(|l| l.contains("Starting plex")),
            "{live:#?}"
        );
        assert!(
            live.iter().any(|l| l.ends_with("plex: waiting 2")),
            "{live:#?}"
        );
        let shown = live.iter().filter(|l| l.contains(" started ")).count();
        let collapsed = live
            .iter()
            .find_map(|l| l.split("… ").nth(1)?.split(" finished").next())
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(0);
        assert_eq!(shown + collapsed, 30, "{rows}: {live:#?}");
    }
    d.rows = 40;
    assert_eq!(tree.live(&d), whole);
}

/// Nothing collapsed is lost: the finished tree prints every step.
#[test]
fn a_collapsed_tree_prints_whole_when_done() {
    let theme = plain();
    let t0 = Instant::now();
    let (mut tree, all, plex) = tall(t0);
    let mut d = draw(&theme, secs(t0, 2));
    d.rows = 12;
    assert!(tree.live(&d).len() <= 12);
    tree.finish(plex, Status::Done, secs(t0, 2));
    tree.finish(all, Status::Done, secs(t0, 2));
    tree.end();
    let printed = tree.take_printable(&d);
    assert_eq!(printed.len(), 32, "{printed:#?}");
    assert!(
        !printed.iter().any(|l| l.contains("finished")),
        "{printed:#?}"
    );
    assert_eq!(tree.live(&d), Vec::<String>::new());
}

/// A settled subtree collapses whole, and the count is of steps; a
/// failure block collapses with its step (the finished tree has it).
#[test]
fn settled_subtrees_and_failure_blocks_collapse_whole() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Validating", "validated"), t0);
    for i in 0..3 {
        let file = tree.add(
            Some(all),
            Labels::new(format!("File {i}"), format!("file {i}")),
            t0,
        );
        let check = tree.add(
            Some(file),
            Labels::new(format!("Check {i}"), format!("check {i}")),
            t0,
        );
        tree.finish(check, Status::Done, t0);
        tree.set_error(file, vec!["bad: one".into(), "bad: two".into()]);
        tree.finish(file, Status::Failed, t0);
    }
    let last = tree.add(Some(all), Labels::new("File 3", "file 3"), t0);
    let mut d = draw(&theme, secs(t0, 1));
    d.rows = 6;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Validating                                              1.0s
        │   ├── … 6 finished, 3 failed
        │   ├── ⠋ File 3                                              1.0s
        ");
    assert!(tree.is_running(last));
    // In the warning role, where a run without a failure is muted
    // (Task 57, plan decision 35).
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut coloured = draw(&theme, secs(t0, 1));
    coloured.colour = true;
    coloured.rows = 6;
    let live = tree.live(&coloured);
    assert!(
        live.contains(&format!(
            "{}{}",
            coloured.paint(Role::Faint, "│   ├── "),
            coloured.paint(Role::Warn, "… 6 finished, 3 failed")
        )),
        "{live:#?}"
    );
}

/// A screen narrower than the "… N finished, M failed" row cuts it,
/// as it cuts a step's line, so the live area never wraps.
#[test]
fn a_collapsed_row_is_cut_to_a_narrow_screen() {
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Validating", "validated"), t0);
    for i in 0..3 {
        let file = tree.add(
            Some(all),
            Labels::new(format!("File {i}"), format!("file {i}")),
            t0,
        );
        tree.set_error(file, vec!["bad".into()]);
        tree.finish(file, Status::Failed, t0);
    }
    tree.add(Some(all), Labels::new("File 3", "file 3"), t0);
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut d = draw(&theme, secs(t0, 1));
    d.colour = true;
    d.rows = 3;
    d.width = 20;
    let live = tree.live(&d);
    assert!(
        live.iter()
            .any(|l| console::strip_ansi_codes(l).contains("… 3 fin")),
        "{live:#?}"
    );
    for line in &live {
        assert!(width(line) <= d.width, "{line:?}: {live:#?}");
    }
}

/// Settled steps at two depths collapse to a line each, at their own
/// depth: a run doesn't join steps of another parent.
#[test]
fn nested_runs_collapse_at_their_own_depth() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Starting", "started"), t0);
    let done = |tree: &mut Tree, parent: usize, name: &str, n: usize| {
        for i in 0..n {
            let id = tree.add(
                Some(parent),
                Labels::new(format!("{name}{i}"), format!("{name}{i} done")),
                t0,
            );
            tree.finish(id, Status::Done, t0);
        }
    };
    done(&mut tree, all, "a", 10);
    let inner = tree.add(Some(all), Labels::new("Inner", "inner done"), t0);
    done(&mut tree, inner, "b", 10);
    tree.add(Some(inner), Labels::new("Last", "last done"), t0);
    let mut d = draw(&theme, secs(t0, 1));
    d.rows = 8;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Starting                                                1.0s
        │   ├── … 10 finished
        │   ├── ⠋ Inner                                               1.0s
        │   │   ├── … 7 finished
        │   │   ├── ✓ b7 done                                         0.0s
        │   │   ├── ✓ b8 done                                         0.0s
        │   │   ├── ✓ b9 done                                         0.0s
        │   │   ├── ⠋ Last                                            1.0s
        ");
}

/// A screen too short even for the running steps collapses every
/// settled step and leaves the rest to the terminal (indicatif draws
/// from the top).
#[test]
fn a_screen_shorter_than_the_running_steps_collapses_everything() {
    let theme = plain();
    let t0 = Instant::now();
    let (tree, _, _) = tall(t0);
    let mut d = draw(&theme, secs(t0, 2));
    d.rows = 3;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Starting containers                                     2.0s
        │   ├── … 30 finished
        │   ├── ⠋ Starting plex                                       2.0s
        │   │   plex: waiting 2
        ");
}

/// Finished siblings on either side of a running one collapse to a
/// line each: a run never reaches across a step still in view.
#[test]
fn a_running_step_splits_the_runs() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Starting", "started"), t0);
    let done = |tree: &mut Tree, name: &str| {
        for i in 0..5 {
            let id = tree.add(
                Some(all),
                Labels::new(format!("{name}{i}"), format!("{name}{i} done")),
                t0,
            );
            tree.finish(id, Status::Done, t0);
        }
    };
    done(&mut tree, "a");
    tree.add(Some(all), Labels::new("B", "b done"), t0);
    done(&mut tree, "c");
    tree.add(Some(all), Labels::new("D", "d done"), t0);
    let mut d = draw(&theme, secs(t0, 1));
    d.rows = 6;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Starting                                                1.0s
        │   ├── … 5 finished
        │   ├── ⠋ B                                                   1.0s
        │   ├── … 4 finished
        │   ├── ✓ c4 done                                             0.0s
        │   ├── ⠋ D                                                   1.0s
        ");
}

/// Each run counts its own failures: a failure in one run doesn't
/// mark the other (Task 57).
#[test]
fn each_collapsed_run_counts_its_own_failures() {
    let theme = plain();
    let t0 = Instant::now();
    let mut tree = Tree::default();
    let all = tree.add(None, Labels::new("Starting", "started"), t0);
    for i in 0..5 {
        let id = tree.add(
            Some(all),
            Labels::new(format!("a{i}"), format!("a{i} done")),
            t0,
        );
        let status = if i == 2 { Status::Failed } else { Status::Done };
        tree.finish(id, status, t0);
    }
    tree.add(Some(all), Labels::new("B", "b done"), t0);
    for i in 0..5 {
        let id = tree.add(
            Some(all),
            Labels::new(format!("c{i}"), format!("c{i} done")),
            t0,
        );
        tree.finish(id, Status::Done, t0);
    }
    tree.add(Some(all), Labels::new("D", "d done"), t0);
    let mut d = draw(&theme, secs(t0, 1));
    d.rows = 6;
    insta::assert_snapshot!(tree.live(&d).join("\n"), @r"
        ├── ⠋ Starting                                                1.0s
        │   ├── … 5 finished, 1 failed
        │   ├── ⠋ B                                                   1.0s
        │   ├── … 4 finished
        │   ├── ✓ c4 done                                             0.0s
        │   ├── ⠋ D                                                   1.0s
        ");
}

/// `step_width` and `time_width` agree with formatting `parts` across
/// every status, duration unit, reason and nesting depth.
#[test]
fn step_width_matches_formatted_parts() {
    let theme = plain();
    let t0 = Instant::now();
    for secs_elapsed in [
        0, 5, 10, 59, 60, 65, 600, 3599, 3600, 3660, 36_000, 86_400, 90_000, 864_000,
    ] {
        let dur = Duration::from_secs(secs_elapsed) + Duration::from_millis(400);
        assert_eq!(time_width(dur), width(&time(dur)), "{secs_elapsed}s");
    }
    let mut tree = Tree::default();
    let root = tree.add(None, Labels::new("Root running", "Root done"), t0);
    let done = tree.add(Some(root), Labels::new("Done run", "Done label"), t0);
    let failed = tree.add(
        Some(root),
        Labels::new("Fail run", "Fail done").failure("Fail label"),
        t0,
    );
    let failed_plain = tree.add(Some(done), Labels::new("Fail2", "Fail2 done"), t0);
    let interrupted = tree.add(Some(root), Labels::new("Int run", "Int done"), t0);
    let stopped = tree.add(Some(root), Labels::new("Stop run", "Stop done"), t0);
    let sub = tree.add(Some(root), Labels::new("Sub run", "Sub done"), t0);
    tree.finish(done, Status::Done, t0 + Duration::from_secs(62));
    tree.set_reason(failed, Some("exit 3".to_owned()));
    tree.finish(failed, Status::Failed, t0 + Duration::from_hours(1));
    tree.finish(failed_plain, Status::Failed, t0 + Duration::from_secs(12));
    tree.finish(
        interrupted,
        Status::Interrupted,
        t0 + Duration::from_secs(9),
    );
    tree.finish(stopped, Status::Stopped, t0 + Duration::from_hours(25));
    tree.finish(sub, Status::SubStepFailed, t0 + Duration::from_mins(2));
    let d = draw(&theme, t0 + Duration::from_secs(5));
    for id in 0..tree.nodes.len() {
        let p = tree.parts(id, &d);
        let formatted = width(&p.lead) + width(&p.left) + GAP + width(&p.right);
        assert_eq!(tree.step_width(id, &d), formatted, "node {id}");
    }
}

/// `live_line_count` matches `1 + under(..., true, tail_shown).len()`
/// across every status, notice cap (with and without hidden notices),
/// error lines, output tails, and log pointer presence.
#[test]
fn live_line_count_matches_under_len() {
    let theme = plain();
    let t0 = Instant::now();
    for pointer in [None, Some("/tmp/run.log".to_owned())] {
        let mut tree = Tree::default();
        tree.set_pointer(pointer.clone());
        let running = tree.add(None, Labels::new("Run", "Run done"), t0);
        for i in 0..5 {
            tree.notice(running, i % 2 == 0, format!("note {i}"));
            tree.output(running, format!("out {i}"));
        }
        let done = tree.add(None, Labels::new("Done", "Done"), t0);
        tree.notice(done, false, "one");
        tree.output(done, "dropped tail");
        tree.finish(done, Status::Done, t0);
        let failed = tree.add(None, Labels::new("Fail", "Fail"), t0);
        tree.set_error(failed, vec!["err 1".to_owned(), "err 2".to_owned()]);
        for i in 0..12 {
            tree.output(failed, format!("f {i}"));
        }
        tree.finish(failed, Status::Failed, t0);
        let interrupted = tree.add(None, Labels::new("Int", "Int"), t0);
        for i in 0..10 {
            tree.output(interrupted, format!("i {i}"));
        }
        tree.finish(interrupted, Status::Interrupted, t0);
        let mut d = draw(&theme, t0);
        d.rows = 12;
        let notice_cap = (d.rows / 4).clamp(1, TAIL);
        let tail_shown = tree.tail_shown(d.rows);
        for id in 0..tree.nodes.len() {
            let actual = 1 + tree.under(id, &d, true, tail_shown).len();
            assert_eq!(
                tree.live_line_count(id, notice_cap, tail_shown),
                actual,
                "pointer={pointer:?} node={id}"
            );
        }
    }
}
