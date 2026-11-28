//! User Sessions and Last login (motd spec, Sections; decision 6;
//! Differences 7 and 8), where sb-go read `who`, then `last -n 5`,
//! `lastlog` and `who -u` (`motd/info.go:151-332`).
//!
//! - User Sessions: logind's sessions over D-Bus (sb-host's `logind`,
//!   ADR-032), counted by the rule of Difference 7: no `manager`,
//!   `manager-early` or `background` session, and no `closing` one (its
//!   user logged out and left a process running; the maintainer,
//!   2026-11-15).
//! - Last login: `/var/log/wtmp` read by `last`'s rules ([`crate::wtmp`];
//!   "Last login, from wtmp"), as a default 26.04 has no `last` (the
//!   maintainer, 2026-11-28), in sb-go's texts.
//!
//! The user and the source go through term-ui's `DisplayText` (decision
//! 24); the times are jiff's, in the local zone.

use std::path::PathBuf;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use sb_host::logind::{Logind, Session};
use serde_json::json;

use crate::Out;
use crate::Paint;
use crate::text::one_line;
use crate::wtmp::{self, End, Login};

/// Where the two sections read: logind on the system bus, wtmp, and the
/// local zone's `TZif` file. The tests point them at a fake bus and files
/// of their own.
#[derive(Clone, Debug)]
pub struct Sources {
    pub logind: Logind,
    pub wtmp: PathBuf,
    pub localtime: PathBuf,
}

impl Sources {
    /// The system bus, and `SB_MOTD_WTMP` or `/var/log/wtmp` (the
    /// variable for the end-to-end tests, as `SB_MOTD_TRAEFIK_URL`).
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_var(std::env::var_os("SB_MOTD_WTMP"))
    }

    fn from_var(wtmp: Option<std::ffi::OsString>) -> Self {
        Self {
            logind: Logind::new(),
            wtmp: wtmp
                .filter(|path| !path.is_empty())
                .map_or_else(|| PathBuf::from("/var/log/wtmp"), PathBuf::from),
            localtime: PathBuf::from("/etc/localtime"),
        }
    }
}

/// The session classes that aren't a login (systemd 256's `class`: the
/// user's service manager and background sessions; Difference 7).
const NOT_LOGINS: [&str; 3] = ["manager", "manager-early", "background"];

/// sb-go's text for no session, or none it can count.
const NO_SESSIONS: &str = "No active sessions";

/// sb-go's text when no login can be shown.
const NO_LOGINS: &str = "No recent logins";

/// User Sessions: logind's sessions counted, `N active session(s)` with
/// the count in the value colour, or `No active sessions`, which is also
/// the text when logind can't be asked (dbus stopped), as for a failed
/// `loginctl` before (Difference 7; the cause in the run log).
pub async fn sessions(logind: &Logind, paint: &Paint) -> String {
    let count = match logind.sessions().await {
        Ok(sessions) => counted(&sessions),
        Err(err) => {
            tracing::warn!(error = %err, "user sessions not read");
            0
        }
    };
    match count {
        0 => NO_SESSIONS.to_string(),
        1 => format!("{} active session", paint.value("1")),
        count => format!("{} active sessions", paint.value(&count.to_string())),
    }
}

/// The sessions that count: of a login's class and not `closing`; a
/// session whose class or state couldn't be read counts.
fn counted(sessions: &[Session]) -> usize {
    sessions
        .iter()
        .filter(|session| {
            session
                .class
                .as_deref()
                .is_none_or(|class| !NOT_LOGINS.contains(&class))
        })
        .filter(|session| session.state.as_deref() != Some("closing"))
        .count()
}

/// User Sessions, and its `--json` value `{active}` (motd spec,
/// `--json`), from the line, which is plain in a `--json` run.
pub async fn sessions_out(logind: &Logind, paint: &Paint) -> Out {
    let line = sessions(logind, paint).await;
    let active = if line == NO_SESSIONS {
        Some(0)
    } else {
        line.split(' ')
            .next()
            .and_then(|count| count.parse::<u64>().ok())
    };
    match active {
        Some(active) => Out::value(line, json!({ "active": active })),
        None => Out::from(line),
    }
}

/// The local zone: `localtime`'s (`/etc/localtime`) `TZif` data through
/// jiff's `TimeZone::tzif`
/// (<https://docs.rs/jiff/0.2.38/jiff/tz/struct.TimeZone.html#method.tzif>),
/// else UTC, as the log viewer reads it (tui's `line::local_zone`; `TZ`
/// isn't read: jiff's `tz-system` feature is off workspace-wide).
fn local_zone(localtime: &std::path::Path) -> TimeZone {
    std::fs::read(localtime)
        .ok()
        .and_then(|data| TimeZone::tzif("localtime", &data).ok())
        .unwrap_or(TimeZone::UTC)
}

/// Last login as shown: the line, and its user and source for `--json`.
struct Shown {
    text: String,
    user: String,
    from: String,
}

/// Last login: wtmp's newest login in sb-go's text, or `No recent
/// logins` (no file, none in it, or it can't be read; the cause in the
/// run log). The file is read on the blocking pool (cli-core's `spawn`;
/// <https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>), with
/// the user lookup `last`'s phantom check makes.
async fn shown(sources: &Sources, paint: &Paint, share: bool) -> Option<Shown> {
    let path = sources.wtmp.clone();
    let read = sb_cli_core::spawn::blocking(move || {
        let host = wtmp::Host::here();
        match wtmp::open(&path) {
            Ok(records) => wtmp::newest_login(records, |record| wtmp::is_phantom(record, &host)),
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "wtmp not read");
                None
            }
        }
    })
    .await;
    let login = read.ok().flatten()?;
    let source = if share {
        crate::redact::mask_source
    } else {
        str::to_string
    };
    Some(text(&login, &local_zone(&sources.localtime), paint, source))
}

/// `login` in sb-go's text (motd spec, "Last login, from wtmp"): `user at
/// Day Mon D HH:MM` then `until HH:MM (duration)`, `until down
/// (duration)`, `until crash (duration)`, `(still logged in)` or nothing
/// for a login that is gone, then `from <source>`, the host as written or
/// `local` for none, passed through `source` (`--share`'s mask) before it
/// is painted. The user, the date, the end and the source are in the
/// value colour.
fn text(login: &Login, zone: &TimeZone, paint: &Paint, source: fn(&str) -> String) -> Shown {
    let record = &login.record;
    let user = shown_field(&record.user);
    let host = shown_field(&record.host);
    let from = source(if host.is_empty() { "local" } else { &host });
    let at = |time: i64, format: &str| {
        Timestamp::from_second(time).map_or_else(
            |_| String::new(),
            |at| at.to_zoned(zone.clone()).strftime(format).to_string(),
        )
    };
    let head = format!(
        "{} at {}",
        paint.value(&user),
        paint.value(&at(record.time, "%a %b %-d %H:%M"))
    );
    let until = |end: &str, to: i64| {
        format!(
            "{head} until {} ({}) from {}",
            paint.value(end),
            duration(to - record.time),
            paint.value(&from)
        )
    };
    let text = match login.end {
        End::Logout(to) => until(&at(to, "%H:%M"), to),
        End::Down(to) => until("down", to),
        End::Crash(to) => until("crash", to),
        End::StillLoggedIn => format!("{head} (still logged in) from {}", paint.value(&from)),
        End::Gone => format!("{head} from {}", paint.value(&from)),
    };
    Shown { text, user, from }
}

/// A wtmp field as one line safe to draw (term-ui's `DisplayText`, as all
/// text sb didn't write), and without Unicode format characters
/// (category Cf, from ICU4X's data,
/// <https://docs.rs/icu_properties/2.4.0/icu_properties/props/struct.GeneralCategory.html>):
/// a local user can write `ut_host` (libutempter, a resolved name under
/// `UseDNS yes`), and U+202E there would show the rest of root's login
/// line reversed. sb-go drops them too.
fn shown_field(bytes: &[u8]) -> String {
    use icu_properties::CodePointMapData;
    use icu_properties::props::GeneralCategory;
    let categories = CodePointMapData::<GeneralCategory>::new();
    one_line(bytes)
        .chars()
        .filter(|&c| categories.get(c) != GeneralCategory::Format)
        .collect()
}

/// `last`'s length (`list` in last.c at v2.39.3): `D+HH:MM` from a day
/// on, else `HH:MM`, the minutes and, past a day, the hours without a
/// sign, and `-00:MM` for less than an hour below zero.
fn duration(secs: i64) -> String {
    let mins = (secs / 60) % 60;
    let hours = (secs / 3600) % 24;
    let days = secs / 86400;
    if days != 0 {
        format!("{days}+{:02}:{:02}", hours.abs(), mins.abs())
    } else if hours != 0 {
        format!("{hours:02}:{:02}", mins.abs())
    } else if secs >= 0 {
        format!("{hours:02}:{mins:02}")
    } else {
        format!("-00:{:02}", mins.abs())
    }
}

/// Last login, and its `--json` value `{user, from, text}` (motd spec,
/// `--json`): the user and the source of the line, plain in a `--json`
/// run; both `null` for `No recent logins`.
pub async fn last_login_out(sources: &Sources, paint: &Paint, share: bool) -> Out {
    match shown(sources, paint, share).await {
        Some(shown) => {
            let value = json!({ "user": shown.user, "from": shown.from, "text": shown.text });
            Out::value(shown.text, value)
        }
        None => Out::value(
            NO_LOGINS.to_string(),
            json!({ "user": null, "from": null, "text": NO_LOGINS }),
        ),
    }
}

/// wtmp files built for the end-to-end tests.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    pub use crate::wtmp::testing::{login, logout, record};
}

#[cfg(test)]
mod tests;
