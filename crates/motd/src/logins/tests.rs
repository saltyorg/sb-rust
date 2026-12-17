//! User Sessions and Last login on invented data only: sessions on a fake
//! bus (sb-host's `bus::testing`), wtmp records the tests build in this
//! architecture's layout, and a `/proc` and `/dev` of their own for
//! `last`'s phantom check. No test reads this host's bus, wtmp, `/proc`
//! or `/dev`.

use std::path::Path;

use jiff::tz::{Offset, TimeZone};
use sb_host::bus::Bus;
use sb_host::bus::testing::{FakeBus, Session as Fake, World};
use sb_host::journal::{Release, Source};
use sb_host::logind::{Logind, Session};

use super::*;
use crate::wtmp::testing::{login, logout, record};
use crate::wtmp::{Host, Record, is_phantom, newest_login};

fn painted() -> Paint {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    Paint::new(&theme, true)
}

/// An invented second: Sat Nov 14 2026 23:10:00 UTC.
const AT: i64 = 1_794_697_800;

fn session(id: &str, class: Option<&str>, state: Option<&str>) -> Session {
    Session {
        id: id.into(),
        class: class.map(Into::into),
        state: state.map(Into::into),
    }
}

#[test]
fn only_open_logins_count() {
    let sessions = [
        session("c1", Some("user"), Some("active")),
        session("c2", Some("manager"), Some("active")),
        session("c3", Some("manager-early"), Some("online")),
        session("c4", Some("background"), Some("active")),
        session("c5", Some("user"), Some("closing")),
        session("c6", Some("user-early"), Some("online")),
        session("c7", Some("greeter"), Some("active")),
        // Unread: they count, as a session show-session didn't answer for.
        session("c8", None, None),
        session("c9", Some("user"), None),
        session("c10", None, Some("closing")),
    ];
    assert_eq!(counted(&sessions), 5);
    assert_eq!(counted(&[]), 0);
}

fn logind(sessions: Vec<Fake>) -> (FakeBus, Logind) {
    let bus = FakeBus::start(World {
        sessions,
        ..World::default()
    });
    let logind = Logind::new().with_bus(bus.bus());
    (bus, logind)
}

#[tokio::test]
async fn sessions_read_as_sb_go_counts_them() {
    let paint = painted();
    let (_bus, one) = logind(vec![
        Fake::new("c2", "manager", "active"),
        Fake::new("c3", "user", "active"),
        Fake::new("c4", "user", "closing"),
    ]);
    assert_eq!(
        sessions(&one, &paint).await,
        format!("{} active session", paint.value("1"))
    );
    let (_bus, three) = logind(vec![
        Fake::new("1", "user", "active"),
        Fake::new("2", "user", "online"),
        Fake::new("3", "user", "active"),
    ]);
    assert_eq!(
        sessions(&three, &paint).await,
        format!("{} active sessions", paint.value("3"))
    );
    let (_bus, none) = logind(vec![Fake::new("c2", "manager", "active")]);
    assert_eq!(sessions(&none, &paint).await, NO_SESSIONS);
    // A change detector (kept as one, the maintainer, 2026-11-26): sb-go's text.
    assert_eq!(NO_SESSIONS, "No active sessions");
}

/// No bus (dbus stopped) or a failing one: sb-go's text for no session.
#[tokio::test]
async fn sessions_without_an_answer_say_no_active_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let address = format!("unix:path={}", dir.path().join("none").display());
    let gone = Logind::new().with_bus(Bus::at(address));
    assert_eq!(sessions(&gone, &Paint::plain()).await, NO_SESSIONS);
    let mut world = World {
        sessions: vec![Fake::new("c3", "user", "active")],
        ..World::default()
    };
    world.failing.insert("ListSessions".into());
    let bus = FakeBus::start(world);
    let failing = Logind::new().with_bus(bus.bus());
    assert_eq!(sessions(&failing, &Paint::plain()).await, NO_SESSIONS);
}

#[tokio::test]
async fn the_sessions_value_is_the_count() {
    use crate::Json;
    let (_bus, three) = logind(vec![
        Fake::new("1", "user", "active"),
        Fake::new("2", "user", "active"),
        Fake::new("3", "user", "active"),
    ]);
    assert_eq!(
        sessions_out(&three, &Paint::plain()).await.json,
        Json::Value(json!({"active": 3}))
    );
    let (_bus, none) = logind(Vec::new());
    assert_eq!(
        sessions_out(&none, &Paint::plain()).await.json,
        Json::Value(json!({"active": 0}))
    );
}

#[test]
fn the_paths_are_the_systems_unless_the_tests_set_them() {
    // The paths compared, never read: the defaults they name.
    let (wtmp, zone) = (Path::new("/var/log/wtmp"), Path::new("/etc/localtime"));
    let none = Sources::from_vars(|_| None, None);
    assert_eq!(
        (none.wtmp.as_path(), none.localtime.as_path()),
        (wtmp, zone)
    );
    let empty = Sources::from_vars(|_| Some("".into()), None);
    assert_eq!(
        (empty.wtmp.as_path(), empty.localtime.as_path()),
        (wtmp, zone)
    );
    let set = Sources::from_vars(|name| Some(format!("/x/{name}").into()), None);
    assert_eq!(set.wtmp, Path::new("/x/SB_MOTD_WTMP"));
    assert_eq!(set.localtime, Path::new("/x/SB_MOTD_LOCALTIME"));
}

/// Records as the file holds them, oldest first, decoded newest first,
/// as the reader gives them.
fn newest_first(file: &[Vec<u8>]) -> Vec<Record> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wtmp");
    std::fs::write(&path, file.concat()).unwrap();
    wtmp::open(&path).unwrap().collect()
}

fn end_of(file: &[Vec<u8>], phantom: bool) -> Option<End> {
    newest_login(newest_first(file), |_| phantom).map(|login| login.end)
}

/// systemd's `utmp_put_reboot`: a zeroed record, `BOOT_TIME`, line `~`,
/// user `reboot` (src/shared/utmp-wtmp.c).
fn boot(time: i64) -> Vec<u8> {
    record(2, 0, b"~", b"reboot", b"6.8.0-1-generic", time)
}

/// systemd's `utmp_put_shutdown` (v255 `src/shared/utmp-wtmp.c`): a
/// zeroed `RUN_LVL` record, pid 0, line `~`, user `shutdown`.
fn shutdown(time: i64) -> Vec<u8> {
    record(1, 0, b"~", b"shutdown", b"6.8.0-1-generic", time)
}

/// A run level record as systemd's `utmp_put_runlevel` writes it: line
/// `~`, user `runlevel`, the level in `ut_pid`'s low byte.
fn runlevel(level: u8, time: i64) -> Vec<u8> {
    record(
        1,
        i32::from(level),
        b"~",
        b"runlevel",
        b"6.8.0-1-generic",
        time,
    )
}

#[test]
fn a_login_alone_is_open_or_gone() {
    let file = [
        boot(AT - 60),
        login(1201, "pts/0", "sbuser", "192.0.2.9", AT),
    ];
    assert_eq!(end_of(&file, false), Some(End::StillLoggedIn));
    assert_eq!(end_of(&file, true), Some(End::Gone));
}

#[test]
fn a_login_ends_at_its_lines_logout() {
    let file = [
        login(1201, "pts/0", "sbuser", "192.0.2.9", AT),
        logout(1201, "pts/1", AT + 30),
        logout(1201, "pts/0", AT + 60),
        logout(1201, "pts/0", AT + 90),
    ];
    // The earliest logout on its line after it wins; another line's
    // doesn't count.
    assert_eq!(end_of(&file, false), Some(End::Logout(AT + 60)));
}

#[test]
fn the_newest_login_is_the_one() {
    let file = [
        login(1201, "pts/0", "older", "192.0.2.1", AT),
        logout(1201, "pts/0", AT + 10),
        login(1301, "pts/1", "newer", "192.0.2.2", AT + 20),
    ];
    let found = newest_login(newest_first(&file), |_| true).unwrap();
    assert_eq!(found.record.user, b"newer");
    assert_eq!(found.end, End::Gone);
}

/// A boot after the login: a crash; a shutdown before that boot: down,
/// at the shutdown.
#[test]
fn a_boot_or_a_shutdown_ends_an_older_login() {
    let crashed = [
        login(1201, "pts/0", "sbuser", "192.0.2.9", AT),
        boot(AT + 600),
    ];
    assert_eq!(end_of(&crashed, false), Some(End::Crash(AT + 600)));
    let down = [
        login(1201, "pts/0", "sbuser", "192.0.2.9", AT),
        shutdown(AT + 300),
        boot(AT + 600),
    ];
    assert_eq!(end_of(&down, false), Some(End::Down(AT + 300)));
}

/// A boot forgets the logouts after it: a logout on the login's line
/// from the next boot doesn't end it.
#[test]
fn a_boot_clears_the_pending_logouts() {
    let file = [
        login(1201, "pts/0", "sbuser", "192.0.2.9", AT),
        boot(AT + 600),
        logout(1201, "pts/0", AT + 900),
    ];
    assert_eq!(end_of(&file, false), Some(End::Crash(AT + 600)));
}

/// The logouts kept are bounded: past `LOGOUT_LINES_MAX` lines they are
/// forgotten and the walk goes on, so a wtmp of millions of lines without
/// a login holds no more. The login is still found, with the logouts
/// nearest it (the last seen) kept.
#[test]
fn the_logouts_kept_are_bounded() {
    let file = |others: usize| {
        let mut file = vec![login(1201, "pts/0", "sbuser", "192.0.2.9", AT)];
        for i in 0..others {
            let at = AT + 1 + i64::try_from(i).unwrap();
            file.push(logout(1201, &format!("pts/{}", i + 1), at));
        }
        file.push(logout(1201, "pts/0", AT + 1_000_000));
        file
    };
    // Its own line's logout and the others fit.
    let fits = file(wtmp::LOGOUT_LINES_MAX - 1);
    assert_eq!(end_of(&fits, false), Some(End::Logout(AT + 1_000_000)));
    // A line already kept, met again at the bound, forgets nothing.
    let mut again = fits.clone();
    again.insert(1, logout(1201, "pts/1", AT));
    assert_eq!(end_of(&again, false), Some(End::Logout(AT + 1_000_000)));
    // One line more: the newest logouts, its own among them, are
    // forgotten.
    let over = file(wtmp::LOGOUT_LINES_MAX);
    assert_eq!(end_of(&over, false), Some(End::StillLoggedIn));
    // A logout nearer the login is kept past the bound.
    let mut near = over.clone();
    near.insert(1, logout(1201, "pts/0", AT + 1));
    assert_eq!(end_of(&near, false), Some(End::Logout(AT + 1)));
}

/// The user-name mapping and the run level branch, each alone: `~` with
/// `shutdown` is a shutdown whatever its pid; `runlevel` is one only at
/// level `0` or `6` (`ut_pid & 255`), so level 3 leaves the login open.
#[test]
fn shutdowns_come_by_name_or_by_run_level() {
    let by_name = [login(1201, "pts/0", "sbuser", "", AT), shutdown(AT + 5)];
    assert_eq!(end_of(&by_name, false), Some(End::Down(AT + 5)));
    for level in *b"06" {
        let by_level = [
            login(1201, "pts/0", "sbuser", "", AT),
            runlevel(level, AT + 5),
        ];
        assert_eq!(end_of(&by_level, false), Some(End::Down(AT + 5)), "{level}");
    }
    let multi_user = [
        login(1201, "pts/0", "sbuser", "", AT),
        runlevel(b'3', AT + 5),
    ];
    assert_eq!(end_of(&multi_user, false), Some(End::StillLoggedIn));
    // `& 255`: the high bytes hold the previous level.
    let masked = record(
        1,
        i32::from(b'6') | (i32::from(b'3') << 8),
        b"~",
        b"runlevel",
        b"",
        AT + 5,
    );
    let file = [login(1201, "pts/0", "sbuser", "", AT), masked];
    assert_eq!(end_of(&file, false), Some(End::Down(AT + 5)));
    // A run level record without `~` is no shutdown.
    let untagged = record(1, i32::from(b'0'), b"x", b"runlevel", b"", AT + 5);
    let file = [login(1201, "pts/0", "sbuser", "", AT), untagged];
    assert_eq!(end_of(&file, false), Some(End::StillLoggedIn));
}

/// `last`'s type corrections: a getty's `LOGIN`, a record without a user
/// (a logout), a clock change and an `INIT_PROCESS` are no login; a
/// record of another type with a user and a line is one.
#[test]
fn records_are_typed_as_last_types_them() {
    let getty = record(6, 900, b"tty1", b"LOGIN", b"", AT + 10);
    let init = record(5, 901, b"tty2", b"", b"", AT + 11);
    let date = record(3, 0, b"{", b"date", b"", AT + 12);
    let old_date = record(4, 0, b"|", b"date", b"", AT + 13);
    let ghost = record(7, 902, b"pts/9", b"", b"", AT + 14);
    let file = [
        login(1201, "pts/0", "sbuser", "", AT),
        getty,
        init,
        date,
        old_date,
        ghost,
    ];
    let found = newest_login(newest_first(&file), |_| false).unwrap();
    assert_eq!(found.record.user, b"sbuser");
    // An empty-user record of type 7 is a logout of its line.
    let file = [
        login(1201, "pts/9", "sbuser", "", AT),
        record(7, 1201, b"pts/9", b"", b"", AT + 4),
    ];
    assert_eq!(end_of(&file, false), Some(End::Logout(AT + 4)));
    // A dead process record with a user still logs its line out.
    let file = [
        login(1201, "pts/2", "sbuser", "", AT),
        record(8, 1201, b"pts/2", b"sbuser", b"", AT + 6),
    ];
    assert_eq!(end_of(&file, false), Some(End::Logout(AT + 6)));
    // Type 1 with a user and a line, not `~`: a login (an old writer).
    let file = [record(1, 77, b"pts/3", b"sbuser", b"", AT)];
    assert_eq!(end_of(&file, false), Some(End::StillLoggedIn));
    // A `~` record of another user keeps its type: a login when it is
    // one, nothing when it isn't.
    let file = [record(7, 77, b"~", b"someone", b"", AT)];
    assert_eq!(end_of(&file, false), Some(End::StillLoggedIn));
    let file = [record(5, 77, b"~", b"someone", b"", AT)];
    assert_eq!(end_of(&file, false), None);
    // A logout without a line is kept for none.
    let file = [login(1201, "", "sbuser", "", AT), logout(1201, "", AT + 1)];
    assert_eq!(end_of(&file, false), Some(End::StillLoggedIn));
}

#[test]
fn no_login_is_none() {
    assert_eq!(end_of(&[], false), None);
    assert_eq!(
        end_of(&[boot(AT), shutdown(AT + 5), boot(AT + 9)], false),
        None
    );
}

/// A user of 32 bytes (no NUL) and an IPv6 host come whole.
#[test]
fn a_long_user_and_an_ipv6_host_come_whole() {
    let user = "u".repeat(32);
    let host = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff";
    let found = newest_login(
        newest_first(&[login(1201, "pts/0", &user, host, AT)]),
        |_| false,
    )
    .unwrap();
    assert_eq!(found.record.user, user.as_bytes());
    assert_eq!(found.record.host, host.as_bytes());
    assert_eq!(found.record.line, b"pts/0");
    assert_eq!(found.record.pid, 1201);
    assert_eq!(found.record.time, AT);
}

/// A PID's every byte is read: 0x12345678 has none zero, so a field
/// read off by one byte shows.
#[test]
fn a_pid_reads_whole() {
    let found = newest_login(
        newest_first(&[login(0x1234_5678, "pts/0", "sbuser", "", AT)]),
        |_| false,
    )
    .unwrap();
    assert_eq!(found.record.pid, 0x1234_5678);
}

/// A time past 2038 reads as written: amd64's is unsigned (glibc 2.40
/// on), arm64's 64 bits.
#[test]
fn a_time_past_2038_reads_as_written() {
    let late = 3_000_000_000;
    let found = newest_login(
        newest_first(&[login(1, "pts/0", "sbuser", "", late)]),
        |_| false,
    )
    .unwrap();
    assert_eq!(found.record.time, late);
}

/// The records of a file, newest first, aligned to the file's start: a
/// partial record at the end is left out; an empty file has none; many
/// come back across reads in order.
#[test]
fn the_file_is_read_newest_first_in_whole_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wtmp");
    let mut bytes = [
        login(1, "pts/0", "first", "", AT),
        login(2, "pts/1", "second", "", AT + 1),
    ]
    .concat();
    bytes.extend_from_slice(&login(3, "pts/2", "torn", "", AT + 2)[..100]);
    std::fs::write(&path, &bytes).unwrap();
    let users: Vec<Vec<u8>> = wtmp::open(&path).unwrap().map(|r| r.user).collect();
    assert_eq!(users, [b"second".to_vec(), b"first".to_vec()]);
    std::fs::write(&path, b"").unwrap();
    assert_eq!(wtmp::open(&path).unwrap().count(), 0);
    let many: Vec<Vec<u8>> = (0..150)
        .map(|i| login(i, "pts/0", "u", "", AT + i64::from(i)))
        .collect();
    std::fs::write(&path, many.concat()).unwrap();
    let pids: Vec<u32> = wtmp::open(&path).unwrap().map(|r| r.pid).collect();
    assert_eq!(pids, (0..150).rev().collect::<Vec<u32>>());
}

/// A path that isn't a regular file isn't read: a FIFO (which would block
/// a plain open), a symbolic link (even to a real file), a directory, or
/// nothing.
#[test]
fn only_a_regular_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::write(&real, login(1, "pts/0", "sbuser", "", AT)).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    std::assert_matches!(wtmp::open(&link), Err(_));
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    let error = wtmp::open(&fifo).unwrap_err();
    assert_eq!(error.to_string(), "not a regular file");
    std::assert_matches!(wtmp::open(dir.path()), Err(_));
    // A hard link: two names for one file, one of them not wtmp's.
    let linked = dir.path().join("linked");
    std::fs::hard_link(&real, &linked).unwrap();
    assert_eq!(
        wtmp::open(&linked).unwrap_err().to_string(),
        "a file with other links"
    );
    std::fs::remove_file(&linked).unwrap();
    std::assert_matches!(wtmp::open(&dir.path().join("none")), Err(_));
    assert_eq!(wtmp::open(&real).unwrap().count(), 1);
}

/// A `/proc` and `/dev` of the test's own, and a user database of one
/// user, `sbuser`, uid `uid`.
fn host(dir: &Path, uid: u32, boot: i64) -> Host {
    std::fs::create_dir_all(dir.join("proc")).unwrap();
    std::fs::create_dir_all(dir.join("dev/pts")).unwrap();
    let uid_of: fn(&str) -> Option<u32> = match uid {
        0 => |name| (name == "sbuser").then_some(0),
        _ => |name| (name == "sbuser").then_some(1001),
    };
    Host {
        boot,
        proc: dir.join("proc"),
        dev: dir.join("dev"),
        uid_of,
    }
}

fn sbuser(pid: i32, line: &str, time: i64) -> Record {
    newest_first(&[login(pid, line, "sbuser", "", time)]).remove(0)
}

/// `last`'s `is_phantom`, each way: a login before this boot, of an
/// unknown user, or whose process holds another uid or none readable is
/// gone; one whose process holds its uid is still logged in.
#[test]
fn a_login_is_gone_unless_its_process_is_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 1001, AT - 100);
    let pid = dir.path().join("proc/1201");
    std::fs::create_dir_all(&pid).unwrap();
    std::fs::write(pid.join("loginuid"), "1001").unwrap();
    assert!(!is_phantom(&sbuser(1201, "pts/0", AT), &host));
    assert!(is_phantom(&sbuser(1201, "pts/0", AT - 101), &host));
    let stranger = newest_first(&[login(1201, "pts/0", "nobody-here", "", AT)]).remove(0);
    assert!(is_phantom(&stranger, &host));
    let not_utf8 = newest_first(&[record(7, 1201, b"pts/0", b"sb\xffuser", b"", AT)]).remove(0);
    assert!(is_phantom(&not_utf8, &host));
    std::fs::write(pid.join("loginuid"), "  1001\n").unwrap();
    assert!(!is_phantom(&sbuser(1201, "pts/0", AT), &host));
    std::fs::write(pid.join("loginuid"), "4294967295").unwrap();
    assert!(is_phantom(&sbuser(1201, "pts/0", AT), &host));
    std::fs::write(pid.join("loginuid"), "x").unwrap();
    assert!(is_phantom(&sbuser(1201, "pts/0", AT), &host));
}

/// Without the process, the terminal decides: `/dev/<line>` owned by the
/// user is still logged in, missing or another's is gone.
#[test]
fn without_its_process_the_terminals_owner_decides() {
    let dir = tempfile::tempdir().unwrap();
    // The test's own files are owned by the uid it runs as.
    let owner = rustix::process::getuid().as_raw();
    let mine = Host {
        uid_of: if owner == 0 {
            |name| (name == "sbuser").then_some(0)
        } else {
            |name| (name == "sbuser").then_some(rustix::process::getuid().as_raw())
        },
        ..host(dir.path(), 1001, AT - 100)
    };
    assert!(is_phantom(&sbuser(4242, "pts/7", AT), &mine), "no terminal");
    std::fs::write(dir.path().join("dev/pts/7"), "").unwrap();
    assert!(!is_phantom(&sbuser(4242, "pts/7", AT), &mine));
    // A process without a loginuid (a kernel without audit) asks the
    // terminal too.
    std::fs::create_dir_all(dir.path().join("proc/4242")).unwrap();
    assert!(!is_phantom(&sbuser(4242, "pts/7", AT), &mine));
    // A line that leaves `/dev`, or names it, isn't looked at.
    std::fs::write(dir.path().join("outside"), "").unwrap();
    for line in ["../outside", "pts/../../outside", "/outside", "", "."] {
        assert!(is_phantom(&sbuser(4242, line, AT), &mine), "{line}");
    }
    let theirs = Host {
        uid_of: |name| (name == "sbuser").then_some(u32::MAX - 1),
        ..mine
    };
    assert!(is_phantom(&sbuser(4242, "pts/7", AT), &theirs));
}

fn shown_text(login: &Login, paint: &Paint) -> String {
    text(login, &TimeZone::UTC, paint, str::to_string).text
}

fn found(file: &[Vec<u8>], phantom: bool) -> Login {
    newest_login(newest_first(file), |_| phantom).unwrap()
}

/// The texts of each case (motd spec, "Last login, from wtmp").
#[test]
fn each_end_reads_in_sb_gos_text() {
    let plain = Paint::plain();
    let one = |end: Vec<u8>, phantom: bool| {
        shown_text(
            &found(
                &[login(1201, "pts/0", "sbuser", "192.0.2.9", AT), end],
                phantom,
            ),
            &plain,
        )
    };
    assert_eq!(
        one(logout(1201, "pts/0", AT + 60), false),
        "sbuser at Sat Nov 14 23:10 until 23:11 (00:01) from 192.0.2.9"
    );
    assert_eq!(
        one(shutdown(AT + 60), false),
        "sbuser at Sat Nov 14 23:10 until down (00:01) from 192.0.2.9"
    );
    assert_eq!(
        one(boot(AT + 86_400 + 2 * 3600 + 3 * 60), false),
        "sbuser at Sat Nov 14 23:10 until crash (1+02:03) from 192.0.2.9"
    );
    assert_eq!(
        one(logout(1201, "pts/1", AT + 60), false),
        "sbuser at Sat Nov 14 23:10 (still logged in) from 192.0.2.9"
    );
    assert_eq!(
        one(logout(1201, "pts/1", AT + 60), true),
        "sbuser at Sat Nov 14 23:10 from 192.0.2.9"
    );
    // No host: a console's `local`.
    let console = found(&[login(1201, "tty1", "root", "", AT)], false);
    assert_eq!(
        shown_text(&console, &plain),
        "root at Sat Nov 14 23:10 (still logged in) from local"
    );
    // A single-digit day unpadded, as sb-go joined `last`'s fields.
    let early = found(
        &[login(1, "pts/0", "sbuser", "laptop", 1_794_009_600)],
        true,
    );
    assert_eq!(
        shown_text(&early, &plain),
        "sbuser at Sat Nov 7 00:00 from laptop"
    );
}

#[test]
fn the_parts_are_in_the_value_colour() {
    let paint = painted();
    let seen = found(
        &[
            login(1201, "pts/0", "sbuser", "2001:db8::1:2:3:4", AT),
            logout(1201, "pts/0", AT + 42 * 60),
        ],
        false,
    );
    assert_eq!(
        shown_text(&seen, &paint),
        format!(
            "{} at {} until {} (00:42) from {}",
            paint.value("sbuser"),
            paint.value("Sat Nov 14 23:10"),
            paint.value("23:52"),
            paint.value("2001:db8::1:2:3:4")
        )
    );
    let open = found(&[login(1201, "pts/0", "sbuser", "192.0.2.9", AT)], false);
    assert_eq!(
        shown_text(&open, &paint),
        format!(
            "{} at {} (still logged in) from {}",
            paint.value("sbuser"),
            paint.value("Sat Nov 14 23:10"),
            paint.value("192.0.2.9")
        )
    );
}

/// The times are the zone's: an hour east, an hour later.
#[test]
fn the_times_are_local() {
    let east = TimeZone::fixed(Offset::constant(1));
    let seen = found(
        &[
            login(1, "pts/0", "sbuser", "", AT),
            logout(1, "pts/0", AT + 60),
        ],
        false,
    );
    assert_eq!(
        text(&seen, &east, &Paint::plain(), str::to_string).text,
        "sbuser at Sun Nov 15 00:10 until 00:11 (00:01) from local"
    );
}

/// last.c's lengths: days with hours and minutes, hours and minutes,
/// minutes, and less than an hour below zero.
#[test]
fn durations_are_lasts() {
    assert_eq!(duration(0), "00:00");
    assert_eq!(duration(59), "00:00");
    assert_eq!(duration(60), "00:01");
    assert_eq!(duration(3599), "00:59");
    assert_eq!(duration(3600), "01:00");
    assert_eq!(duration(23 * 3600 + 59 * 60), "23:59");
    assert_eq!(duration(86_400), "1+00:00");
    assert_eq!(duration(10 * 86_400 + 5 * 3600 + 7 * 60), "10+05:07");
    assert_eq!(duration(-60), "-00:01");
    assert_eq!(duration(-5 * 60 - 30), "-00:05");
    // A clock set back by hours keeps the hours' sign, as C's `%02d`.
    assert_eq!(duration(-3600 - 120), "-1:02");
    assert_eq!(duration(-86_400 - 3600), "-1+01:00");
}

/// `--share` masks the source before it is painted: an address as sb-go's
/// mask, a host name as `[HOST]`, `local` as it is.
#[test]
fn share_masks_the_source() {
    for (host, masked) in [
        ("192.0.2.9", "xxx.xxx.xxx.xxx"),
        ("2001:db8::9", "xxxx:xxxx:xxxx:xxxx"),
        ("laptop.example.org", "[HOST]"),
        ("", "local"),
    ] {
        let seen = found(&[login(1, "pts/0", "sbuser", host, AT)], false);
        let shown = text(
            &seen,
            &TimeZone::UTC,
            &Paint::plain(),
            crate::redact::mask_source,
        );
        assert_eq!(
            shown.text,
            format!("sbuser at Sat Nov 14 23:10 (still logged in) from {masked}")
        );
        assert_eq!(shown.from, masked);
    }
}

/// A user and a host are made safe to draw: escape sequences (OSC with
/// BEL, CSI), C1 bytes and invalid UTF-8 don't reach the terminal. The
/// 8-bit CSI (`\xc2\x9b`, U+009B) takes the `i` after it as its final
/// byte, as a terminal would.
#[test]
fn the_user_and_the_host_go_through_display_text() {
    let evil = b"ev\x1b]0;x\x07\x1b[2J\xc2\x9bil\xff";
    let seen = found(&[record(7, 1, b"pts/0", evil, evil, AT)], false);
    let shown = text(&seen, &TimeZone::UTC, &Paint::plain(), str::to_string);
    assert_eq!(shown.user, "evl\u{fffd}");
    assert_eq!(shown.from, "evl\u{fffd}");
    assert_eq!(
        shown.text,
        "evl\u{fffd} at Sat Nov 14 23:10 (still logged in) from evl\u{fffd}"
    );
    assert!(!shown.text.contains('\x1b'));
}

/// Format characters (Cf) go: U+202E, RIGHT-TO-LEFT OVERRIDE, would
/// show the rest of the line reversed, and U+200B and U+FEFF hide; a
/// mark (U+0301, Mn) and other letters stay.
#[test]
fn format_characters_go() {
    let user = "a\u{202e}b\u{200b}c\u{feff}e\u{301}";
    let host = "\u{202e}192.0.2.9";
    let seen = found(
        &[record(7, 1, b"pts/0", user.as_bytes(), host.as_bytes(), AT)],
        false,
    );
    let shown = text(&seen, &TimeZone::UTC, &Paint::plain(), str::to_string);
    assert_eq!(shown.user, "abce\u{301}");
    assert_eq!(shown.from, "192.0.2.9");
    assert_eq!(shown_field("Ünïcödé 名前".as_bytes()), "Ünïcödé 名前");
}

/// Last login through its file: a login with its logout (no phantom
/// check of this host's processes) in a zone file that isn't there (UTC),
/// and its `--json` value; no file, an empty one and one without a login
/// read `No recent logins`, `null`s in the value.
#[tokio::test]
async fn last_login_reads_its_file() {
    use crate::Json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wtmp");
    let sources = Sources {
        logind: Logind::new().with_bus(Bus::at("unix:path=/nonexistent/bus")),
        wtmp: path.clone(),
        localtime: dir.path().join("no-localtime"),
        journal: None,
    };
    let plain = Paint::plain();
    let none = json!({"user": null, "from": null, "text": "No recent logins"});
    let out = last_login_out(&sources, &plain, false).await;
    assert_eq!(
        (out.text.as_str(), &out.json),
        (NO_LOGINS, &Json::Value(none.clone()))
    );
    std::fs::write(&path, b"").unwrap();
    assert_eq!(
        last_login_out(&sources, &plain, false).await.text,
        NO_LOGINS
    );
    std::fs::write(&path, boot(AT)).unwrap();
    assert_eq!(
        last_login_out(&sources, &plain, false).await.json,
        Json::Value(none)
    );
    std::fs::write(
        &path,
        [
            login(1201, "pts/0", "sbuser", "2001:db8::1:2:3:4", AT),
            logout(1201, "pts/0", AT + 42 * 60),
        ]
        .concat(),
    )
    .unwrap();
    let out = last_login_out(&sources, &plain, false).await;
    let line = "sbuser at Sat Nov 14 23:10 until 23:52 (00:42) from 2001:db8::1:2:3:4";
    assert_eq!(out.text, line);
    assert_eq!(
        out.json,
        Json::Value(json!({"user": "sbuser", "from": "2001:db8::1:2:3:4", "text": line}))
    );
    let shared = last_login_out(&sources, &plain, true).await;
    assert_eq!(
        shared.text,
        "sbuser at Sat Nov 14 23:10 until 23:52 (00:42) from xxxx:xxxx:xxxx:xxxx"
    );
}

/// A zone file read for the times: one that doesn't parse is UTC.
#[test]
fn a_zone_file_that_isnt_tzif_is_utc() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("localtime");
    std::fs::write(&bad, b"not a zone").unwrap();
    assert_eq!(local_zone(&bad), TimeZone::UTC);
    assert_eq!(local_zone(&dir.path().join("none")), TimeZone::UTC);
}

/// The journal source: `SB_JOURNAL_DIR`'s directory, else the host's,
/// and none without a release.
#[test]
fn the_journal_is_the_hosts_unless_the_tests_set_one() {
    let release = Release::parse("26.04").unwrap();
    let local = Sources::from_vars(|_| None, Some(release));
    assert_eq!(local.journal, Some((Source::Local, release)));
    let dir = Sources::from_vars(
        |name| (name == "SB_JOURNAL_DIR").then(|| "/x/journal".into()),
        Some(release),
    );
    assert_eq!(
        dir.journal,
        Some((Source::Directory("/x/journal".into()), release))
    );
    assert_eq!(Sources::from_vars(|_| None, None).journal, None);
}

/// A login of 2020, before any boot of the test's host, so it is gone
/// without a look at the host's processes.
const OLD: i64 = 1_600_000_000;

/// A journal file with logind's new-session and removed-session entries
/// for leader 1201's session `c3`, at these seconds.
fn logind_journal(dir: &Path, new: i64, removed: Option<i64>) -> Source {
    use sb_host::journal::testing::crafted::{boot_field, journal_of};
    let mut rows = vec![(sb_host::sessions::NEW_SESSION, new)];
    rows.extend(removed.map(|at| (sb_host::sessions::REMOVED_SESSION, at)));
    let payloads: Vec<Vec<Vec<u8>>> = rows
        .iter()
        .map(|(id, _)| {
            vec![
                [b"MESSAGE_ID=".as_slice(), id].concat(),
                b"SESSION_ID=c3".to_vec(),
                b"LEADER=1201".to_vec(),
                boot_field(7),
                b"_SYSTEMD_UNIT=systemd-logind.service".to_vec(),
                b"_UID=0".to_vec(),
            ]
        })
        .collect();
    let refs: Vec<Vec<&[u8]>> = payloads
        .iter()
        .map(|p| p.iter().map(Vec::as_slice).collect())
        .collect();
    let items: Vec<&[&[u8]]> = refs.iter().map(Vec::as_slice).collect();
    let (mut c, offsets) = journal_of(&items);
    for (&e, &(_, second)) in offsets.iter().zip(&rows) {
        c.set(e + 24, u64::try_from(second).unwrap() * 1_000_000);
        let e = usize::try_from(e).unwrap();
        c.b[e + 40..e + 56].copy_from_slice(&[7; 16]);
    }
    let file = c.file();
    let path = dir.join(format!("system-{new}-{}.journal", removed.unwrap_or(0)));
    std::fs::copy(file.path(), &path).unwrap();
    Source::Files(vec![path])
}

/// A gone login wtmp has no logout for (every ended 26.04 login) takes
/// its end from logind's journal entries: `until HH:MM (duration)`; with
/// no removal there, or no journal, it stays gone.
#[tokio::test]
async fn a_gone_logins_end_comes_from_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let wtmp = dir.path().join("wtmp");
    std::fs::write(&wtmp, login(1201, "pts/0", "sbuser", "192.0.2.9", OLD)).unwrap();
    let release = Release::parse("26.04").unwrap();
    let sources = |journal| Sources {
        logind: Logind::new().with_bus(Bus::at("unix:path=/nonexistent/bus")),
        wtmp: wtmp.clone(),
        localtime: dir.path().join("no-localtime"),
        journal,
    };
    let plain = Paint::plain();
    let ended = logind_journal(dir.path(), OLD - 1, Some(OLD + 42 * 60));
    assert_eq!(
        last_login_out(&sources(Some((ended, release))), &plain, false)
            .await
            .text,
        "sbuser at Sun Sep 13 12:26 until 13:08 (00:42) from 192.0.2.9"
    );
    let open = logind_journal(dir.path(), OLD - 1, None);
    assert_eq!(
        last_login_out(&sources(Some((open, release))), &plain, false)
            .await
            .text,
        "sbuser at Sun Sep 13 12:26 from 192.0.2.9"
    );
    let missing = Source::Directory(dir.path().join("no-journal"));
    assert_eq!(
        last_login_out(&sources(Some((missing, release))), &plain, false)
            .await
            .text,
        "sbuser at Sun Sep 13 12:26 from 192.0.2.9"
    );
    assert_eq!(
        last_login_out(&sources(None), &plain, false).await.text,
        "sbuser at Sun Sep 13 12:26 from 192.0.2.9"
    );
}

/// Only a gone login is looked up: one with its wtmp logout keeps it,
/// whatever the journal says.
#[tokio::test]
async fn a_logged_out_login_keeps_its_wtmp_logout() {
    let dir = tempfile::tempdir().unwrap();
    let wtmp = dir.path().join("wtmp");
    std::fs::write(
        &wtmp,
        [
            login(1201, "pts/0", "sbuser", "192.0.2.9", OLD),
            logout(1201, "pts/0", OLD + 60),
        ]
        .concat(),
    )
    .unwrap();
    let release = Release::parse("24.04").unwrap();
    let journal = logind_journal(dir.path(), OLD - 1, Some(OLD + 42 * 60));
    let sources = Sources {
        logind: Logind::new().with_bus(Bus::at("unix:path=/nonexistent/bus")),
        wtmp,
        localtime: dir.path().join("no-localtime"),
        journal: Some((journal, release)),
    };
    assert_eq!(
        last_login_out(&sources, &Paint::plain(), false).await.text,
        "sbuser at Sun Sep 13 12:26 until 12:27 (00:01) from 192.0.2.9"
    );
}
