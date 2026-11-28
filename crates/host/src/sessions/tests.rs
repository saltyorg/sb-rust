//! A session's end on invented journal files (sb-journal's crafted
//! files): logind's two entries with their fields, times and boots, never
//! this host's journal.

use super::*;
use sb_journal::testing::crafted::{boot_field, journal_of};
use sb_journal::{Release, Source};

/// An invented login: Sat Nov 14 2026 23:10:00 UTC.
const LOGIN: i64 = 1_794_697_800;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).expect("a time")
}

/// One entry: its catalogue ID, session ID, leader, boot and second;
/// logind's (journald's trusted `_SYSTEMD_UNIT` and `_UID` its own) or a
/// user's forgery (`logger --journald` as uid 1000, in a session scope);
/// a `None` field left out.
#[derive(Clone, Copy)]
struct Entry {
    id: &'static [u8],
    session: Option<&'static str>,
    leader: u32,
    boot: u8,
    boot_field: bool,
    second: i64,
    /// journald's trusted `_SYSTEMD_UNIT` and `_UID`.
    unit: &'static str,
    uid: &'static str,
}

fn new(session: &'static str, leader: u32, boot: u8, second: i64) -> Entry {
    Entry {
        id: NEW_SESSION,
        session: Some(session),
        leader,
        boot,
        boot_field: true,
        second,
        unit: "systemd-logind.service",
        uid: "0",
    }
}

/// A user's forgery: their own uid, in their session's scope.
fn forged(entry: Entry) -> Entry {
    Entry {
        unit: "session-c5.scope",
        uid: "1000",
        ..entry
    }
}

fn removed(session: &'static str, leader: u32, boot: u8, second: i64) -> Entry {
    Entry {
        id: REMOVED_SESSION,
        ..new(session, leader, boot, second)
    }
}

/// A journal file of `entries`, oldest first, each with logind's fields,
/// its boot and its time; opened as journalctl's `--file` would.
fn journal(entries: &[Entry]) -> (tempfile::NamedTempFile, Journal) {
    let payloads: Vec<Vec<Vec<u8>>> = entries
        .iter()
        .map(|entry| {
            let mut payloads = vec![
                [b"MESSAGE_ID=".as_slice(), entry.id].concat(),
                format!("LEADER={}", entry.leader).into_bytes(),
                b"SYSLOG_IDENTIFIER=systemd-logind".to_vec(),
            ];
            if let Some(session) = entry.session {
                payloads.push(format!("SESSION_ID={session}").into_bytes());
            }
            if entry.boot_field {
                payloads.push(boot_field(entry.boot));
            }
            payloads.push(format!("_SYSTEMD_UNIT={}", entry.unit).into_bytes());
            payloads.push(format!("_UID={}", entry.uid).into_bytes());
            payloads
        })
        .collect();
    let refs: Vec<Vec<&[u8]>> = payloads
        .iter()
        .map(|p| p.iter().map(Vec::as_slice).collect())
        .collect();
    let items: Vec<&[&[u8]]> = refs.iter().map(Vec::as_slice).collect();
    let (mut c, offsets) = journal_of(&items);
    for (&e, entry) in offsets.iter().zip(entries) {
        let micros = u64::try_from(entry.second).expect("after 1970") * 1_000_000;
        // The entry's realtime and boot, after its header and seqnum (as
        // sb-journal's `boot_file_in` sets them).
        c.set(e + 24, micros);
        let e = usize::try_from(e).expect("small");
        c.b[e + 40..e + 56].copy_from_slice(&[entry.boot; 16]);
    }
    let file = c.file();
    let release = Release::parse("26.04").expect("supported");
    let journal =
        Journal::open(Source::Files(vec![file.path().to_path_buf()]), &release).expect("opens");
    (file, journal)
}

#[test]
fn the_end_is_logind_removing_the_leaders_session() {
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN - 1),
        new("c4", 1301, 7, LOGIN + 5),
        removed("c4", 1301, 7, LOGIN + 20),
        removed("c3", 1201, 7, LOGIN + 42 * 60),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 42 * 60)));
    assert_eq!(session_end(&j, 1301, at(LOGIN + 6)), Some(at(LOGIN + 20)));
}

/// No entry for the leader, a session not yet removed, or a new-session
/// entry too far from the wtmp login: no end.
#[test]
fn without_both_entries_there_is_no_end() {
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN),
        new("c9", 1401, 7, LOGIN - 3600),
        removed("c9", 1401, 7, LOGIN - 60),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), None, "still open");
    assert_eq!(session_end(&j, 999, at(LOGIN)), None, "no such leader");
    assert_eq!(
        session_end(&j, 1401, at(LOGIN)),
        None,
        "another login of that PID"
    );
    // Within a minute either side.
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN - 60),
        removed("c3", 1201, 7, LOGIN + 5),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 5)));
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN + 61),
        removed("c3", 1201, 7, LOGIN + 90),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), None);
}

/// A PID and a session ID reused in another boot: the boot of the
/// login's own new-session entry decides, and of two near ones the newest.
#[test]
fn the_logins_own_boot_and_session_decide() {
    let (_file, j) = journal(&[
        new("5", 1201, 1, LOGIN - 50),
        removed("5", 1201, 1, LOGIN - 40),
        new("5", 1201, 2, LOGIN),
        removed("5", 1201, 1, LOGIN + 30),
        removed("5", 1201, 2, LOGIN + 600),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 600)));
}

/// A removal before its session began (a clock set back, an ID reused)
/// isn't the end; the first one after it is.
#[test]
fn a_removal_before_the_start_is_passed_over() {
    let (_file, j) = journal(&[
        removed("c3", 1201, 7, LOGIN - 10),
        new("c3", 1201, 7, LOGIN),
        removed("c3", 1201, 7, LOGIN + 70),
        removed("c3", 1201, 7, LOGIN + 80),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 70)));
}

/// An empty journal, or one with other entries alone.
#[test]
fn an_empty_journal_has_no_end() {
    let (_file, j) = journal(&[removed("c3", 1201, 7, LOGIN + 5)]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), None);
}

/// Of two new-session entries of the leader within the minute (a PID
/// reused soon after a reboot, by a session without a wtmp record), the
/// nearest the login is its own, not the newest.
#[test]
fn the_nearest_new_session_is_the_logins() {
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN - 5),
        new("c9", 1201, 7, LOGIN + 50),
        removed("c3", 1201, 7, LOGIN + 30),
        removed("c9", 1201, 7, LOGIN + 55),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 30)));
}

/// The window's edges count, a second past them doesn't.
#[test]
fn the_window_is_a_minute_either_way_inclusive() {
    for (start, found) in [(-60, true), (60, true), (-61, false), (61, false)] {
        let (_file, j) = journal(&[
            new("c3", 1201, 7, LOGIN + start),
            removed("c3", 1201, 7, LOGIN + 120),
        ]);
        let end = session_end(&j, 1201, at(LOGIN));
        assert_eq!(end, found.then(|| at(LOGIN + 120)), "{start}");
    }
}

/// A removal in the same second as the session's start is its end.
#[test]
fn a_removal_at_the_start_counts() {
    let (_file, j) = journal(&[new("c3", 1201, 7, LOGIN), removed("c3", 1201, 7, LOGIN)]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN)));
}

/// A user's forged entries are no logind's: an earlier forged removal of
/// the session doesn't end it, and forged new sessions of its leader,
/// more than a page of them, don't hide it.
#[test]
fn forged_entries_are_passed_over() {
    let (_file, j) = journal(&[
        new("c3", 1201, 7, LOGIN),
        forged(removed("c3", 1201, 7, LOGIN + 10)),
        removed("c3", 1201, 7, LOGIN + 600),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 600)));
    let mut entries = vec![new("c3", 1201, 7, LOGIN)];
    entries.extend((1..=40).map(|i| forged(new("c9", 1201, 7, LOGIN + i))));
    entries.push(forged(removed("c9", 1201, 7, LOGIN + 45)));
    entries.push(removed("c3", 1201, 7, LOGIN + 600));
    let (_file, j) = journal(&entries);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 600)));
    // A forged session alone: no end.
    let (_file, j) = journal(&[
        forged(new("c3", 1201, 7, LOGIN)),
        forged(removed("c3", 1201, 7, LOGIN + 5)),
    ]);
    assert_eq!(session_end(&j, 1201, at(LOGIN)), None);
}

/// The nearest new-session entry without a `SESSION_ID` or a `_BOOT_ID`
/// gives no end, after one lookup: no other entry is tried.
#[test]
fn the_nearest_entry_without_its_fields_gives_no_end() {
    let no_session = Entry {
        session: None,
        ..new("c3", 1201, 7, LOGIN)
    };
    let no_boot = Entry {
        boot_field: false,
        ..new("c3", 1201, 7, LOGIN)
    };
    for nearest in [no_session, no_boot] {
        let (_file, j) = journal(&[
            new("c2", 1201, 7, LOGIN - 30),
            nearest,
            removed("c2", 1201, 7, LOGIN + 5),
            removed("c3", 1201, 7, LOGIN + 5),
        ]);
        let mut lookups = 0;
        let end = session_end_with(
            |q| {
                lookups += 1;
                matching(&j, q)
            },
            1201,
            at(LOGIN),
        );
        assert_eq!((end, lookups), (None, 1));
    }
    // Both lookups when it has them.
    let (_file, j) = journal(&[new("c3", 1201, 7, LOGIN), removed("c3", 1201, 7, LOGIN + 5)]);
    let mut lookups = 0;
    let end = session_end_with(
        |q| {
            lookups += 1;
            matching(&j, q)
        },
        1201,
        at(LOGIN),
    );
    assert_eq!((end, lookups), (Some(at(LOGIN + 5)), 2));
}

/// Each trusted field alone keeps a forgery out: root's other daemons
/// relay fields they were given (a container's journald log driver, as
/// `docker.service`, uid 0), and a user's unit can't be logind's while
/// its uid is theirs.
#[test]
fn each_trusted_field_alone_passes_a_forgery_over() {
    let root_relay = |entry: Entry| Entry {
        unit: "docker.service",
        uid: "0",
        ..entry
    };
    let users_unit = |entry: Entry| Entry {
        unit: "systemd-logind.service",
        uid: "1000",
        ..entry
    };
    for forge in [root_relay, users_unit] {
        let (_file, j) = journal(&[
            new("c3", 1201, 7, LOGIN),
            forge(removed("c3", 1201, 7, LOGIN + 10)),
            removed("c3", 1201, 7, LOGIN + 600),
        ]);
        assert_eq!(session_end(&j, 1201, at(LOGIN)), Some(at(LOGIN + 600)));
        let (_file, j) = journal(&[
            forge(new("c3", 1201, 7, LOGIN)),
            forge(removed("c3", 1201, 7, LOGIN + 5)),
        ]);
        assert_eq!(session_end(&j, 1201, at(LOGIN)), None);
    }
}
