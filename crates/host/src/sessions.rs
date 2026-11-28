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
    let leader = leader.to_string();
    let new = query(&[(b"MESSAGE_ID", NEW_SESSION), (b"LEADER", leader.as_bytes())])?;
    let started = matching(journal, &new)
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
    let removed = query(&[
        (b"MESSAGE_ID", REMOVED_SESSION),
        (b"SESSION_ID", &session),
        (b"_BOOT_ID", &boot),
    ])?;
    matching(journal, &removed)
        .into_iter()
        .filter_map(|record| record.realtime())
        .find(|&at| at >= start)
}

#[cfg(test)]
mod tests;
