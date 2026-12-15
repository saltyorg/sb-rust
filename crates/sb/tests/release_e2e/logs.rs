//! `sb logs` through the built binary (tui spec, Testing Strategy, "End
//! to end"): systemd on a fake bus (sb-host's `bus::testing`), crafted journal
//! files through `SB_JOURNAL_DIR`, the run log in the test's directory.
//! Runs before the screen are piped; the screen runs on a PTY
//! (portable-pty), read through vt100: the picker's rows, Enter opens a
//! service's log, an appended entry appears while following, Esc back to
//! the picker, `q` exits 0, Ctrl-C exits 130, the terminal restored
//! (alternate screen left, mouse off, the PTY's termios read back in
//! canonical mode with echo), and no log content in the run log. Root
//! runs (`SB_TEST_ROOT=1`): `logs` needs root, and a run that isn't root
//! would relaunch through sudo (the world's stand-in refuses it); the help
//! test runs without it, as `--help` and a parse error never relaunch.
//! sb reads the host's release (its journal rules), the systemd-coredump
//! user's entry and the local time zone as it does on a host, on purpose:
//! the entries are the crafted journal's, and the tests compare what any
//! supported host shows the same (a time's width, not its value).

use crate::common;
use crate::logs_pty;
use crate::root_gate;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use logs_pty::{Pty, Stdout, World};
use sb_docker::testing::{FakeEngine, Options};
use sb_host::journal::testing::crafted::{
    Crafted, D_ENTRY_ARRAY, D_ENTRY_OFFSET, D_N_ENTRIES, H_ARENA_SIZE, H_ENTRY_ARRAY_OFFSET,
    H_N_ENTRIES,
};

/// The unit whose log the tests open.
const APP: &str = "saltbox_managed_app";

/// A string the run log must never hold: it is only in a log's content.
const MARKER: &str = "content-marker-7f3a";

/// `list-units`: two Saltbox units and docker; another unit the default
/// filters leave out.
const UNITS: &str = r#"[
{"unit":"saltbox_managed_app.service","load":"loaded","active":"active","sub":"running","description":"app"},
{"unit":"saltbox_managed_backup.service","load":"loaded","active":"failed","sub":"failed","description":"backup"},
{"unit":"docker.service","load":"loaded","active":"active","sub":"running","description":"Docker"},
{"unit":"ssh.service","load":"loaded","active":"active","sub":"running","description":"ssh"}
]"#;

const UNIT_FILES: &str = r#"[
{"unit_file":"saltbox_managed_app.service","state":"enabled","vendor_preset":null},
{"unit_file":"saltbox_managed_backup.service","state":"enabled","vendor_preset":null},
{"unit_file":"docker.service","state":"enabled","vendor_preset":null}
]"#;

/// A world's journal files.
trait Journal {
    fn write_journal(&self);
    fn append(&self);
    fn write_long_journal(&self, n: usize);
    fn write_messages(&self, messages: &[String]);
}

impl Journal for World {
    /// `APP`'s journal: three entries of its own and one of another unit.
    fn write_journal(&self) {
        self.follows();
        let unit = format!("_SYSTEMD_UNIT={APP}.service");
        let marker = format!("MESSAGE=a line with {MARKER}");
        let entries: [&[&[u8]]; 4] = [
            &[
                b"MESSAGE=hello from app",
                unit.as_bytes(),
                b"SYSLOG_IDENTIFIER=app",
                b"SYSLOG_PID=42",
            ],
            &[b"MESSAGE=not this unit", b"_SYSTEMD_UNIT=docker.service"],
            &[
                marker.as_bytes(),
                unit.as_bytes(),
                b"SYSLOG_IDENTIFIER=app",
                b"SYSLOG_PID=42",
            ],
            &[
                b"MESSAGE=ready",
                unit.as_bytes(),
                b"SYSLOG_IDENTIFIER=app",
                b"SYSLOG_PID=42",
            ],
        ];
        journal_file(&self.journal().join("system.journal"), 1, &entries);
    }

    /// `APP`'s journal of `n` entries, `line 0` on, with `the needle
    /// here` as entry 100's message: far outside the 500 lines a viewer
    /// loads.
    fn write_long_journal(&self, n: usize) {
        self.follows();
        let messages: Vec<String> = (0..n)
            .map(|i| {
                if i == 100 {
                    "MESSAGE=the needle here".to_string()
                } else {
                    format!("MESSAGE=line {i}")
                }
            })
            .collect();
        self.write_messages(&messages);
    }

    /// `APP`'s journal of an entry for each of `messages`
    /// (`MESSAGE=...`), in order.
    fn write_messages(&self, messages: &[String]) {
        let unit = format!("_SYSTEMD_UNIT={APP}.service");
        let payloads: Vec<[&[u8]; 4]> = messages
            .iter()
            .map(|m| {
                [
                    m.as_bytes(),
                    unit.as_bytes(),
                    b"SYSLOG_IDENTIFIER=app".as_slice(),
                    b"SYSLOG_PID=42".as_slice(),
                ]
            })
            .collect();
        let entries: Vec<&[&[u8]]> = payloads.iter().map(<[&[u8]; 4]>::as_slice).collect();
        journal_file(&self.journal().join("system.journal"), 1, &entries);
    }

    /// A second file with one more entry, as journald's next file would
    /// come (renamed into place, so the follow's watch sees it whole).
    fn append(&self) {
        let unit = format!("_SYSTEMD_UNIT={APP}.service");
        let entries: [&[&[u8]]; 1] = [&[
            b"MESSAGE=appended while following",
            unit.as_bytes(),
            b"SYSLOG_IDENTIFIER=app",
            b"SYSLOG_PID=42",
        ]];
        let part = self.dir.path().join("next.part");
        journal_file(&part, 10, &entries);
        std::fs::rename(&part, self.journal().join("user-1000.journal")).expect("rename");
    }
}

/// A journal file at `path` of one entry per element of `entries`, each
/// carrying the payloads given, seqnums from `first`, one second apart
/// and ten minutes ago: sb-journal's crafted builder, as its
/// `journal_of` lays the objects out, with times set.
fn journal_file(path: &Path, first: u64, entries: &[&[&[u8]]]) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let base = (now - 600) * 1_000_000;
    let mut c = Crafted::new();
    c.hash_table(7);
    let main = c.array(&[], entries.len(), 0);
    let mut objects: Vec<(Vec<u8>, u64)> = Vec::new();
    let mut items_of = Vec::new();
    for payloads in entries {
        let mut items = Vec::new();
        for &payload in *payloads {
            let d = if let Some(&(_, d)) = objects.iter().find(|(p, _)| p == payload) {
                d
            } else {
                let d = c.data(payload);
                objects.push((payload.to_vec(), d));
                d
            };
            items.push(d);
        }
        items_of.push(items);
    }
    let offsets: Vec<u64> = items_of
        .iter()
        .zip(first..)
        .map(|(items, seqnum)| {
            let e = c.entry(seqnum, items);
            // The entry's realtime, after the object header and seqnum.
            c.set(e + 24, base + seqnum * 1_000_000);
            e
        })
        .collect();
    for (k, &e) in (0..).zip(&offsets) {
        c.set_array_item(main, k, e);
    }
    for &(_, d) in &objects {
        let listing: Vec<u64> = offsets
            .iter()
            .zip(&items_of)
            .filter(|(_, items)| items.contains(&d))
            .map(|(&e, _)| e)
            .collect();
        c.set(d + D_ENTRY_OFFSET, listing[0]);
        c.set(d + D_N_ENTRIES, listing.len() as u64);
        let rest = c.array(&listing[1..], 0, 0);
        c.set(d + D_ENTRY_ARRAY, rest);
        if listing.len() > 1 {
            c.set_tail(d, rest, listing.len() as u64 - 1);
        }
    }
    c.set(H_N_ENTRIES, offsets.len() as u64);
    c.set(H_ENTRY_ARRAY_OFFSET, main);
    c.set(H_ARENA_SIZE, c.b.len() as u64 - 272);
    std::fs::write(path, &c.b).expect("journal file");
}

/// Extra positional arguments fail with exit 2 before relaunching.
#[test]
fn extra_arg_is_refused() {
    // In a world, so its stand-in refuses sudo if `logs` ever took the
    // argument and relaunched.
    let out = World::new("[]", "[]").piped(&["logs", "x"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// No services: sb-go's message, extended to both kinds, exit 0, before
/// any screen (so piped too).
#[test]
fn no_services_print_the_message_and_exit_0() {
    if !root_gate::requested() {
        return;
    }
    let engine = FakeEngine::start(Options {
        inspects: Vec::new(),
        ..Options::default()
    })
    .expect("the fake Engine API");
    let world = World::new("[]", "[]").on_docker(engine.host());
    let out = world.piped(&["logs"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "No matching systemd services or Docker containers found.\n"
    );
    assert!(out.status.success(), "{out:?}");
}

/// No services and Docker unreachable: not "nothing found" (Docker's
/// containers weren't seen), so the picker opens with the Containers
/// section's one row, which needs a terminal.
#[test]
fn no_services_and_no_docker_open_the_picker_with_the_unreachable_row() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new("[]", "[]");
    let out = world.without_terminal(&["logs"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Docker unreachable: "), "{}", pty.contents());
    pty.send(b"\r");
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    pty.assert_restored();
    assert!(
        world.log().contains("Docker unreachable"),
        "{}",
        world.log()
    );
}

/// No system bus (dbus stopped): host's error in the error block, exit 1.
#[test]
fn a_failing_service_list_is_an_error() {
    if !root_gate::requested() {
        return;
    }
    let world = World::without_bus();
    let out = world.piped(&["logs"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to list systemd services"),
        "{stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
}

/// Services but no terminal at all (no `/dev/tty`, stdout a pipe): the
/// error, exit 1, nothing on stdout.
#[test]
fn no_terminal_is_an_error_with_nothing_on_stdout() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let out = world.without_terminal(&["logs"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("sb logs needs a terminal to choose a log"),
        "{stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
}

/// A journal directory that can't be read: the error block before the
/// screen, exit 1.
#[test]
fn an_unreadable_journal_is_an_error_before_the_screen() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    std::fs::remove_dir(world.journal()).expect("no journal");
    let mut pty = Pty::spawn(&["logs"], world.envs());
    let status = pty.exit();
    assert_eq!(status.exit_code(), 1, "{}", pty.contents());
    assert!(
        pty.contents().contains("read the journal directory"),
        "{}",
        pty.contents()
    );
    assert!(!pty.parser.screen().alternate_screen());
}

/// The picker lists the Saltbox services, Enter opens one's log, a new
/// entry appears while following, Esc goes back, `q` exits 0 with the
/// terminal restored; the run log has the source and none of its
/// content.
#[test]
fn the_picker_opens_a_services_log_which_follows() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    // The whole screen: its last row is drawn last.
    assert!(pty.showing("Docker unreachable: "), "{}", pty.contents());
    let screen = pty.contents();
    // The failed unit heads the list, under Needs attention.
    assert!(screen.contains("› saltbox_managed_backup"), "{screen}");
    assert!(screen.contains("saltbox_managed_app"), "{screen}");
    assert!(screen.contains("✗ failed"), "{screen}");
    assert!(!screen.contains("ssh"), "{screen}");
    // No daemon in the test's environment: the Containers section's row.
    assert!(screen.contains("Docker unreachable: "), "{screen}");
    assert!(pty.parser.screen().alternate_screen());
    // Past Needs attention and docker: the app.
    pty.send(b"jj\r");
    assert!(pty.showing("app[42]: hello from app"), "{}", pty.contents());
    assert!(pty.showing("--- following ---"), "{}", pty.contents());
    let screen = pty.contents();
    assert!(screen.contains("app[42]: ready"), "{screen}");
    assert!(!screen.contains("not this unit"), "{screen}");
    world.append();
    assert!(
        pty.showing("appended while following"),
        "{}",
        pty.contents()
    );
    pty.send(b"\x1b");
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}");
    pty.assert_restored();
    let log = world.log();
    assert!(log.contains("source opened"), "{log}");
    assert!(log.contains(APP), "{log}");
    assert!(!log.contains(MARKER), "{log}");
}

/// Ctrl-C in the viewer: exit 130, quietly, the terminal restored.
#[test]
fn ctrl_c_exits_130_with_the_terminal_restored() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    assert!(pty.showing("hello from app"), "{}", pty.contents());
    pty.send(b"\x03");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 130, "{}", pty.contents());
    pty.assert_restored();
    assert!(!pty.contents().contains("ERROR"), "{}", pty.contents());
}

/// Ctrl-C in the picker: exit 130 too.
#[test]
fn ctrl_c_in_the_picker_exits_130() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"\x03");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 130, "{}", pty.contents());
    pty.assert_restored();
}

/// `q` in the viewer quits sb, exit 0, rather than going back.
#[test]
fn q_in_the_viewer_quits() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    assert!(pty.showing("hello from app"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}");
    pty.assert_restored();
}

/// The keys overlay through sb (tui spec, "Keys: one map for every
/// screen", Testing): `?` shows the picker's keys and `q` only closes
/// them; in the log `?` shows the viewer's, the footer names its keys;
/// `q` then quits, exit 0.
#[test]
fn question_mark_shows_the_keys_in_the_picker_and_the_log() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("? keys · q quit"), "{}", pty.contents());
    pty.send(b"?");
    assert!(pty.showing("Keys: log picker"), "{}", pty.contents());
    // `q` closes the keys; the picker goes on (it opens the log below).
    pty.send(b"q");
    pty.send(b"jj\r");
    assert!(pty.showing("hello from app"), "{}", pty.contents());
    assert!(
        pty.showing("Esc back · / search · f follow"),
        "{}",
        pty.contents()
    );
    pty.send(b"?");
    assert!(pty.showing("Keys: log viewer"), "{}", pty.contents());
    // `q` closes them and the log goes on: `/` opens the search line,
    // which only a live viewer with the keys closed shows (a `/` under
    // the keys would only close them).
    pty.send(b"q");
    pty.send(b"/");
    assert!(pty.showing("Search:"), "{}", pty.contents());
    // Esc alone (with `q` in the same read it would be Alt+q), the footer
    // back, then `q` quits.
    pty.send(b"\x1b");
    assert!(pty.showing("Esc back · / search"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}");
    pty.assert_restored();
}

/// `sb logs` raises the soft `RLIMIT_NOFILE` as journalctl does, read back
/// in the running sb; the hard limit stays.
#[test]
fn the_open_files_limit_is_raised() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut pty = Pty::spawn_shell(r#"ulimit -Sn 1024 && exec "$0" logs"#, &[], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    let (soft, hard) = pty.open_files_limit();
    assert_eq!(
        soft,
        Some(logs_pty::raised_open_files(hard)),
        "hard {hard:?}"
    );
    // Raised from the shell's 1024, where the hard limit allows it.
    if hard.is_none_or(|hard| hard > 1024) {
        assert_ne!(soft, Some(1024));
    }
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
}

/// How a search for `hello` lights the app's first line on screen with
/// `extra` set (no value removes a variable): whether `hello` is drawn in
/// reverse video, `from` after it not, and `hello`'s background.
fn hello_lit(args: &[&str], extra: &[(&str, Option<&str>)]) -> (bool, bool, vt100::Color) {
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let mut envs = world.envs();
    envs.extend(
        extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned))),
    );
    let mut pty = Pty::spawn(args, envs);
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    assert!(pty.showing("app[42]: hello from app"), "{}", pty.contents());
    pty.send(b"/hello\r");
    assert!(pty.showing("/hello 1/1"), "{}", pty.contents());
    let screen = pty.parser.screen();
    let (row, text) = screen
        .rows(0, 100)
        .enumerate()
        .find(|(_, text)| text.contains("app[42]: hello from app"))
        .expect("the line");
    let at = |word: &str| {
        let col = text.find(word).expect("the word");
        let row = u16::try_from(row).expect("a row");
        let col = u16::try_from(col).expect("a column");
        screen.cell(row, col).expect("a cell").clone()
    };
    let (hello, from) = (at("hello"), at("from"));
    // The column is a byte offset: right while the row's lead is ASCII.
    assert_eq!((hello.contents(), from.contents()), ("h", "f"));
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    (hello.inverse(), from.inverse(), hello.bgcolor())
}

/// A match is drawn in reverse video with colour off (`NO_COLOR`,
/// `--color=never`) and under the 16 colours, in `SearchHit`'s background
/// under truecolor and 256 (the maintainer, 2026-11-14; tui spec,
/// decision 23).
#[test]
fn a_match_is_reversed_with_colour_off_and_in_sixteen_colours() {
    if !root_gate::requested() {
        return;
    }
    let reversed = (true, false, vt100::Color::Default);
    assert_eq!(hello_lit(&["logs"], &[]), reversed, "NO_COLOR");
    assert_eq!(
        hello_lit(&["logs", "--color=never"], &[("NO_COLOR", None)]),
        reversed,
        "--color=never"
    );
    assert_eq!(
        hello_lit(
            &["logs"],
            &[("NO_COLOR", None), ("SB_COLOR_PROFILE", Some("ansi"))]
        ),
        reversed,
        "ansi"
    );
    for profile in ["truecolor", "ansi256"] {
        let (inverse, _, bg) = hello_lit(
            &["logs"],
            &[("NO_COLOR", None), ("SB_COLOR_PROFILE", Some(profile))],
        );
        assert!(!inverse, "{profile}");
        assert_ne!(bg, vt100::Color::Default, "{profile}");
    }
}

/// A dotted service name opens its own log (sb-host lists it without
/// `.service`).
#[test]
fn a_dotted_service_name_opens_its_log() {
    if !root_gate::requested() {
        return;
    }
    let units = r#"[{"unit":"saltbox_managed_a.b.service","load":"loaded","active":"active","sub":"running","description":"a.b"}]"#;
    let files =
        r#"[{"unit_file":"saltbox_managed_a.b.service","state":"enabled","vendor_preset":null}]"#;
    let world = World::new(units, files);
    world.follows();
    let unit = "_SYSTEMD_UNIT=saltbox_managed_a.b.service";
    let entries: [&[&[u8]]; 1] = [&[b"MESSAGE=dotted unit line", unit.as_bytes()]];
    journal_file(&world.journal().join("system.journal"), 1, &entries);
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (1)"), "{}", pty.contents());
    pty.send(b"\r");
    assert!(pty.showing("dotted unit line"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
}

/// A service's change shows within a refresh, without input: the picker
/// reads the services again every 5 s (tui spec, success criterion 4),
/// and the run log has the change but none of the refresh's own records.
/// The bound is the 5 s and a second, after a run of `sb version` timed
/// here and now, so a loaded host's costs are on both sides: a picker
/// that missed a refresh takes up to 10 s.
#[test]
fn a_service_change_shows_within_six_seconds() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let quick = std::time::Instant::now();
    let version = common::sb().arg("version").output().expect("sb version");
    assert!(version.status.success(), "sb version: {version:?}");
    let bound = quick.elapsed() + std::time::Duration::from_secs(6);
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Needs attention (1)"), "{}", pty.contents());
    let recovered = UNITS.replace(
        r#""active":"failed","sub":"failed""#,
        r#""active":"active","sub":"running""#,
    );
    world.set_units(&recovered);
    let changed = std::time::Instant::now();
    assert!(pty.showing("all healthy"), "{}", pty.contents());
    assert!(
        changed.elapsed() < bound,
        "{:?}, past {bound:?}",
        changed.elapsed()
    );
    assert!(
        !pty.contents().contains("Needs attention"),
        "{}",
        pty.contents()
    );
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    // The refresh that saw it wrote none of its read's records (tui spec,
    // "Verification notes": the refresh's run log): the list is logged
    // once, for the first load, with no systemctl child (the bus,
    // ADR-032), and the change is logged.
    let log = world.log();
    let children = log
        .lines()
        .filter(|line| line.contains("child started") && line.contains("systemctl"))
        .count();
    assert_eq!(children, 0, "{log}");
    assert_eq!(log.matches("systemd services listed").count(), 1, "{log}");
    assert!(
        log.lines()
            .any(|line| line.contains("service state changed")
                && line.contains("saltbox_managed_backup")
                && line.contains("active=active")),
        "{log}"
    );
}

/// Piped stdout (tui spec, "The inline fallback"): the picker on the
/// terminal (`/dev/tty`), then the chosen log on stdout, a pipe the test
/// owns and keeps open (`Pty::spawn_with_stdout_pipe`), plain, with its
/// time and origin: the tail, then an appended entry once the follow is
/// on; Ctrl-C, a signal once the screen is gone, ends it by SIGINT, the
/// terminal restored and none of the log in the run log. A watched pipe
/// whose reader stays open keeps the stream going.
#[test]
fn piped_stdout_picks_on_the_terminal_and_streams_the_log() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let (mut pty, reader) = Pty::spawn_with_stdout_pipe(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    assert!(pty.parser.screen().alternate_screen());
    pty.send(b"jj\r");
    let shown = || format!("{}\nthe run log:\n{}", pty.contents(), world.log());
    // `write_journal`'s three entries of APP's.
    let (stdout, tail) = logs_pty::lines_from(Stdout::new(reader), 3, shown);
    for (line, message) in
        tail.iter()
            .zip(["hello from app", &format!("a line with {MARKER}"), "ready"])
    {
        // `2026-11-13T10:04:05+0000 app[42]: <message>`.
        let (time, rest) = line.split_once(' ').expect("a time");
        assert_eq!(time.len(), 24, "{line}");
        assert_eq!(rest, format!("app[42]: {message}\n"));
    }
    assert!(!tail.concat().contains('\x1b'), "{tail:?}");
    // The follow's watch is on: the append is seen by its wake, not by
    // the follow's first batch (sb-tui's journal source tests that).
    log_holding(&world, "journal follow started");
    world.append();
    let shown = || format!("{}\nthe run log:\n{}", pty.contents(), world.log());
    let (stdout, appended) = logs_pty::lines_from(stdout, 1, shown);
    assert!(
        appended[0].ends_with("app[42]: appended while following\n"),
        "{appended:?}"
    );
    pty.send(b"\x03");
    let status = pty.exit_showing(|| format!("the run log:\n{}", world.log()));
    assert_eq!(status.signal(), Some("Interrupt"), "{}", pty.contents());
    pty.assert_restored();
    drop(stdout);
    let log = world.log();
    assert!(log.contains("stream ended"), "{log}");
    assert!(!log.contains(MARKER), "{log}");
}

/// The run log once it holds `text`, within `logs_pty::WAIT`.
fn log_holding(world: &World, text: &str) -> String {
    logs_pty::file_holding(&world.dir.path().join("logs/sb.log"), text)
}

/// sb's exit after the reader went: the quiet 141, by its own code (no
/// shell between), the terminal restored and no error block.
fn assert_quiet_141(pty: &mut Pty, world: &World) {
    let status = pty.exit_showing(|| format!("the run log:\n{}", world.log()));
    assert_eq!(
        (status.exit_code(), status.signal()),
        (141, None),
        "{}\nthe run log:\n{}",
        pty.contents(),
        world.log()
    );
    pty.assert_restored();
    assert!(!pty.contents().contains('✗'), "{}", pty.contents());
}

/// The reader gone before the stream (tui spec, "The inline fallback"):
/// the stream's first write, or the reader-gone watch, ends it with
/// cli-core's quiet 141. stdout is a pipe the test owns and closes
/// (bat's and uutils' pattern); the PTY is sb's terminal through
/// `setsid --ctty` (`Pty::spawn_with_stdout_pipe`).
#[test]
fn a_reader_gone_before_the_stream_ends_it_with_141() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let (mut pty, reader) = Pty::spawn_with_stdout_pipe(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    drop(reader);
    pty.send(b"jj\r");
    assert_quiet_141(&mut pty, &world);
}

/// A reader that stops reading (`sb logs | less`, paused): the stream's
/// write waits on the full pipe, and Ctrl-C still ends sb by SIGINT at
/// once, not when the reader reads again; what the pipe got is whole
/// lines, in order. The tail's 500 lines of about 340 bytes are far more
/// than a pipe holds (64 KiB, pipe(7)); the pipe is full once the bytes
/// waiting in it (`FIONREAD`, rustix's `ioctl_fionread`) stop growing.
#[test]
fn ctrl_c_ends_a_stream_whose_reader_stopped_reading() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.follows();
    let wide = "x".repeat(300);
    let messages: Vec<String> = (0..600)
        .map(|i| format!("MESSAGE=line {i} {wide}"))
        .collect();
    world.write_messages(&messages);
    let (mut pty, reader) = Pty::spawn_with_stdout_pipe(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    let deadline = std::time::Instant::now() + logs_pty::WAIT;
    let mut waiting = 0;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let now = rustix::io::ioctl_fionread(&reader).expect("FIONREAD");
        if now > 32_768 && now == waiting {
            break;
        }
        waiting = now;
        assert!(
            std::time::Instant::now() < deadline,
            "the pipe never filled ({waiting} bytes):\n{}\nthe run log:\n{}",
            pty.contents(),
            world.log()
        );
    }
    pty.send(b"\x03");
    let status = pty.exit_showing(|| format!("the run log:\n{}", world.log()));
    assert_eq!(status.signal(), Some("Interrupt"), "{}", pty.contents());
    pty.assert_restored();
    let mut got = String::new();
    std::io::Read::read_to_string(&mut Stdout::new(reader), &mut got).expect("stdout");
    assert!(
        got.ends_with('\n'),
        "a cut line at the end: {:?}",
        &got[got.len().saturating_sub(80)..]
    );
    for (n, line) in got.lines().enumerate() {
        assert!(
            line.ends_with(&format!("app[42]: line {} {wide}", 100 + n)),
            "line {n}: {line}"
        );
    }
}

/// The reader gone after the tail, with nothing new in the journal: sb
/// sees it go without writing (cli-core's reader-gone watch, as
/// `journalctl -f` does) and ends with the quiet 141 at once. Each step
/// waits on a fact: the tail's lines read from the pipe, the follow's
/// start in the run log, then the close.
#[test]
fn a_reader_gone_after_the_tail_ends_the_stream_with_141() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_journal();
    let (mut pty, reader) = Pty::spawn_with_stdout_pipe(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    let shown = || format!("{}\nthe run log:\n{}", pty.contents(), world.log());
    // `write_journal`'s three entries of APP's, the last one `ready`.
    let (stdout, tail) = logs_pty::lines_from(Stdout::new(reader), 3, shown);
    assert!(tail[2].ends_with("app[42]: ready\n"), "{tail:?}");
    log_holding(&world, "journal follow started");
    drop(stdout);
    assert_quiet_141(&mut pty, &world);
    let log = world.log();
    let ended = log
        .lines()
        .find(|l| l.contains("stream ended"))
        .unwrap_or_else(|| panic!("no stream ended in the run log:\n{log}"));
    // The watch's error, `ErrorKind::BrokenPipe` itself, reads `broken
    // pipe`; a failed write's EPIPE reads `Broken pipe (os error 32)`. So
    // this says the watch ended the stream, not a write.
    assert!(ended.contains(r#"Err("broken pipe")"#), "{ended}");
}

/// The whole-log search on a PTY (tui spec, "Whole-log search, save and
/// print"): a match far outside the loaded lines is found, `N` loads its
/// surroundings and shows it, numbered; Esc clears the search.
#[test]
fn a_search_reaches_a_match_outside_the_loaded_lines() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_long_journal(3_000);
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    assert!(pty.showing("app[42]: line 2999"), "{}", pty.contents());
    assert!(!pty.contents().contains("the needle here"));
    pty.send(b"/needle\r");
    // Read to the start of the log: one match, none current.
    assert!(pty.showing("/needle -/1"), "{}", pty.contents());
    pty.send(b"N");
    assert!(
        pty.showing("app[42]: the needle here"),
        "{}",
        pty.contents()
    );
    assert!(pty.showing("/needle 1/1"), "{}", pty.contents());
    // The jump's whole frame: the match on the top row, the window's last
    // row 27 entries on (the footer takes the screen's last row).
    assert!(pty.showing("app[42]: line 127"), "{}", pty.contents());
    assert!(!pty.contents().contains("following"), "{}", pty.contents());
    pty.send(b"\x1b");
    assert!(pty.showing("/ search"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    pty.assert_restored();
    let log = world.log();
    assert!(log.contains("journal search started"), "{log}");
    assert!(!log.contains("needle"), "{log}");
}

/// Home and End in a service's log (tui spec, "Home and End: the log's
/// ends"), as for a container's: `g` the log's first line, read from the
/// start, the header saying so, not following; `G` the newest line,
/// following again.
#[test]
fn home_and_end_reach_a_services_ends() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(UNITS, UNIT_FILES);
    world.write_long_journal(3_000);
    let mut pty = Pty::spawn(&["logs"], world.envs());
    assert!(pty.showing("Services (3)"), "{}", pty.contents());
    pty.send(b"jj\r");
    assert!(pty.showing("app[42]: line 2999"), "{}", pty.contents());
    pty.send(b"g");
    assert!(pty.showing("app[42]: line 0"), "{}", pty.contents());
    assert!(pty.showing("--- start of log ---"), "{}", pty.contents());
    assert!(pty.showing("at the start · "), "{}", pty.contents());
    // The whole frame: the marker on the top row, the window's last row
    // 26 entries on (the footer takes the screen's last row).
    assert!(pty.showing("app[42]: line 26"), "{}", pty.contents());
    assert!(!pty.contents().contains("following"), "{}", pty.contents());
    pty.send(b"G");
    assert!(pty.showing("app[42]: line 2999"), "{}", pty.contents());
    assert!(pty.showing("following"), "{}", pty.contents());
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    pty.assert_restored();
}
