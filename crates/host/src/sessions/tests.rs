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

/// One entry: its catalogue ID, session ID, leader, boot and second.
struct Entry {
    id: &'static [u8],
    session: &'static str,
    leader: u32,
    boot: u8,
    second: i64,
}

fn new(session: &'static str, leader: u32, boot: u8, second: i64) -> Entry {
    Entry {
        id: NEW_SESSION,
        session,
        leader,
        boot,
        second,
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
            vec![
                [b"MESSAGE_ID=".as_slice(), entry.id].concat(),
                format!("SESSION_ID={}", entry.session).into_bytes(),
                format!("LEADER={}", entry.leader).into_bytes(),
                boot_field(entry.boot),
                b"SYSLOG_IDENTIFIER=systemd-logind".to_vec(),
            ]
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
