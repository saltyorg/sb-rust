//! When a login's session ended, from logind's own journal entries (host
//! spec, "logind's sessions"; motd spec, "Last login, from wtmp"; the
//! maintainer, 2026-11-28): for a wtmp login whose logout wtmp lacks, as
//! every ended login on 26.04.
//!
//! logind writes two catalogued entries per session, each with structured
//! fields (systemd's `src/login/logind-session.c`, `session_start` and
//! `session_finalize`, at v249 and v259; the IDs in
//! `catalog/systemd.catalog.in`), at `LOG_INFO` for every class but
//! `background` (`LOG_DEBUG` there, so absent at logind's default level),
//! the removal only for a session that started: "New session"
//! (`MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66`) and "Removed session"
//! (`MESSAGE_ID=3354939424b4456d9802ca8333ed424a`), both carrying
//! `SESSION_ID`, `LEADER` and journald's `_BOOT_ID`. An SSH login's leader
//! is the process whose PID sshd writes into the wtmp record for a normal
//! user on 22.04, 24.04 and 26.04, and for root on 26.04; for root on
//! 22.04 and 24.04 wtmp has the session's child, and no end is found
//! (the motd platform note and Known limits). So the end is found by
//! fields alone, never by a message's text:
//! 1. the "New session" entry with `LEADER=<ut_pid>` nearest the wtmp
//!    login, within a minute either side, gives the session's
//!    `SESSION_ID` and `_BOOT_ID` (a PID is reused only once its process
//!    is gone, and an ID only in another boot);
//! 2. the oldest "Removed session" entry with that `SESSION_ID` and
//!    `_BOOT_ID`, not before the first, is the end.
//!
//! Why logind's and not sshd's `pam_unix(...): session closed` entry: sshd
//! writes nothing when its session process is killed, where logind still
//! removes the session once its last process ends; and sshd's entry has
//! no catalogue ID, so telling it from the same process's other entries
//! would need its text. The cost: a session whose user left a process
//! running ends when that process does.
//!
//! `MESSAGE_ID`, `LEADER` and `SESSION_ID` are fields any local user can
//! write (`logger --journald`), and root reads the users' journals too,
//! so both lookups also match two fields journald itself sets from the
//! writing process, which no client can give
//! (<https://www.freedesktop.org/software/systemd/man/latest/systemd.journal-fields.html>,
//! "Trusted Journal Fields"): `_SYSTEMD_UNIT=systemd-logind.service` and
//! `_UID=0`. A forged removal, or 32 forged new sessions burying the real
//! one, then match nothing.

use jiff::{SignedDuration, Timestamp};
use sb_journal::{FieldName, Journal, Limits, Position, Query, Record};

/// logind's "New session" entry's catalogue ID.
pub const NEW_SESSION: &[u8] = b"8d45620c1a4348dbb17410da57c60c66";

/// logind's "Removed session" entry's catalogue ID.
pub const REMOVED_SESSION: &[u8] = b"3354939424b4456d9802ca8333ed424a";

/// How far from the wtmp login logind's "New session" may be: logind
/// writes it during the PAM session, sshd the wtmp record just after.
const NEAR: SignedDuration = SignedDuration::from_secs(60);

/// How many entries each lookup reads, newest first: a leader's PID
/// reused in older boots, and a session ID's two entries.
const PAGE: usize = 32;

/// The trusted fields both lookups match: logind's own unit, as root.
const LOGIND_TRUSTED: [(&[u8], &[u8]); 2] = [
    (b"_SYSTEMD_UNIT", b"systemd-logind.service"),
    (b"_UID", b"0"),
];

fn field(name: &[u8]) -> FieldName {
    FieldName::new(name).expect("a valid field name")
}

fn query(pairs: &[(&[u8], &[u8])]) -> Option<Query> {
    let mut pairs = pairs.iter();
    let &(name, value) = pairs.next()?;
    let mut q = Query::field(&field(name), value);
    for &(name, value) in pairs {
        q = q.and(Query::field(&field(name), value)).ok()?;
    }
    Some(q)
}

/// A query of `pairs` and [`LOGIND_TRUSTED`]'s fields, all of them.
fn logind_query(pairs: &[(&[u8], &[u8])]) -> Option<Query> {
    let all: Vec<(&[u8], &[u8])> = pairs.iter().copied().chain(LOGIND_TRUSTED).collect();
    query(&all)
}

fn matching(journal: &Journal, q: &Query) -> Vec<Record> {
    let page = journal.page(q, &Position::Tail, PAGE, &Limits::default());
    if !page.errors.is_empty() {
        tracing::info!(errors = ?page.errors, "journal read with errors for a session's end");
    }
    page.records
}

/// When logind removed the session whose leader is `leader`, begun at
/// `login` by wtmp, or `None` when the journal doesn't have both entries
/// (rotated past them, unreadable, or the session still open). Blocks: a
/// caller on a runtime runs it under `spawn_blocking`.
#[must_use]
pub fn session_end(journal: &Journal, leader: u32, login: Timestamp) -> Option<Timestamp> {
    session_end_with(|q| matching(journal, q), leader, login)
}

/// [`session_end`] over `lookup`, a journal's matching records for a
/// query (the tests count the lookups).
fn session_end_with(
    mut lookup: impl FnMut(&Query) -> Vec<Record>,
    leader: u32,
    login: Timestamp,
) -> Option<Timestamp> {
    let leader = leader.to_string();
    let new = logind_query(&[(b"MESSAGE_ID", NEW_SESSION), (b"LEADER", leader.as_bytes())])?;
    let started = lookup(&new)
        .into_iter()
        .filter_map(|record| {
            let distance = record.realtime()?.duration_since(login).abs();
            (distance <= NEAR).then_some((distance, record))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, record)| record)?;
    let start = started.realtime()?;
    let session = started.field(&field(b"SESSION_ID"))?.to_vec();
    let boot = started.field(&field(b"_BOOT_ID"))?.to_vec();
    let removed = logind_query(&[
        (b"MESSAGE_ID", REMOVED_SESSION),
        (b"SESSION_ID", &session),
        (b"_BOOT_ID", &boot),
    ])?;
    lookup(&removed)
        .into_iter()
        .filter_map(|record| record.realtime())
        .find(|&at| at >= start)
}

#[cfg(test)]
mod tests;
