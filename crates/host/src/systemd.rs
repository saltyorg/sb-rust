//! The systemd service list (host spec, "systemd services"; sb-go's
//! host/systemd.go), with sb-go's duration texts for motd.
//!
//! [`Systemd::services`] asks systemd's manager over the system bus
//! (ADR-032; host spec, assumption 4, amended 2026-11-28), through
//! `zbus_systemd`'s generated `systemd1` proxies
//! (<https://docs.rs/zbus_systemd/0.26201.0/zbus_systemd/systemd1/index.html>),
//! the calls `systemctl` itself makes: `ListUnitsByPatterns` and
//! `ListUnitFilesByPatterns` at once, then the matched units' two
//! timestamps and their timers' next runs as properties, also at once.
//! Each round is limited to 10 s and takes the caller's token, so the
//! call takes at most two limits.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use tokio_util::sync::CancellationToken;
use zbus::OwnedObjectPath;
use zbus::proxy::CacheProperties;
use zbus_systemd::systemd1::{ManagerProxy, TimerProxy, UnitProxy};

use crate::bus::{Bus, bounded, round};

/// sb-go's prefix of the units Saltbox manages.
const MANAGED_PREFIX: &str = "saltbox_managed_";

/// Each round's limit (host spec, difference 7: once each systemctl
/// call's).
const TIMEOUT: Duration = Duration::from_secs(10);

/// Which services to list: sb-go's `ServiceFilter`, on the name without
/// `.service`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    /// Names starting with this.
    Prefix(String),
    /// This name exactly.
    Exact(String),
}

impl Filter {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Prefix(prefix) => name.starts_with(prefix.as_str()),
            Self::Exact(exact) => name == exact,
        }
    }

    /// The unit pattern for this filter's units of `suffix` (`.service`,
    /// `.timer`): `<prefix>*<suffix>` or `<name><suffix>`, as systemctl
    /// passes it to `ListUnitsByPatterns`. systemd matches a unit pattern
    /// with fnmatch(3) ("Parameter Syntax",
    /// <https://www.freedesktop.org/software/systemd/man/latest/systemctl.html#Parameter%20Syntax>),
    /// and systemd passes `FNM_NOESCAPE`, which the page doesn't say
    /// (v249's `list_units_filtered` in src/core/dbus-manager.c and
    /// `unit_file_get_list` in src/shared/install.c:
    /// <https://github.com/systemd/systemd/blob/v249/src/core/dbus-manager.c>,
    /// <https://github.com/systemd/systemd/blob/v249/src/shared/install.c>).
    /// So `\` is literal and stays as it is (a systemd-escaped name, such
    /// as `\x2d`, matches itself; checked on systemd 249), and the filter's
    /// own `*`, `?` and `[`, which no valid unit name holds, become the
    /// bracket forms `[*]`, `[?]` and `[[]`, the only literal forms
    /// without escapes.
    fn pattern(&self, suffix: &str) -> String {
        let (text, glob) = match self {
            Self::Prefix(prefix) => (prefix, "*"),
            Self::Exact(exact) => (exact, ""),
        };
        let mut pattern = String::with_capacity(text.len() + suffix.len() + 1);
        for c in text.chars() {
            match c {
                '*' => pattern.push_str("[*]"),
                '?' => pattern.push_str("[?]"),
                '[' => pattern.push_str("[[]"),
                _ => pattern.push(c),
            }
        }
        pattern.push_str(glob);
        pattern.push_str(suffix);
        pattern
    }
}

/// sb-go's `DefaultFilters`: the Saltbox-managed units and `docker`.
#[must_use]
pub fn default_filters() -> Vec<Filter> {
    vec![
        Filter::Prefix(MANAGED_PREFIX.to_string()),
        Filter::Exact("docker".to_string()),
    ]
}

/// The default filters plus each of `names` exactly, `.service` stripped
/// and empty names skipped (sb-go's `FiltersWithAdditional`; motd.yml's
/// configured services).
#[must_use]
pub fn with_additional<S: AsRef<str>>(names: &[S]) -> Vec<Filter> {
    let mut filters = default_filters();
    for name in names {
        let name = name.as_ref();
        let name = name.strip_suffix(".service").unwrap_or(name);
        if !name.is_empty() {
            filters.push(Filter::Exact(name.to_string()));
        }
    }
    filters
}

/// One matched service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The unit's name without `.service`.
    pub name: String,
    /// The active state (`active`, `inactive`, `failed`, `activating`, ...).
    pub active: String,
    /// The sub state (`running`, `dead`, `exited`, `auto-restart`, ...).
    pub sub: String,
    /// The unit file's state (`enabled`, `disabled`, `static`, ...), when
    /// the unit-file listing has one.
    pub unit_file_state: Option<String>,
    /// When the unit last entered its active state, when known.
    pub active_enter: Option<Timestamp>,
    /// When the unit last changed state, when known (the log picker's
    /// "failed 2h ago", tui spec).
    pub state_change: Option<Timestamp>,
    /// Its timer (`<name>.timer`), when one is loaded.
    pub timer: Option<Timer>,
}

/// A service's timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timer {
    /// The timer's active state.
    pub active: String,
    /// The timer's sub state (`waiting`, ...).
    pub sub: String,
    /// Its next run, when one is scheduled.
    pub next: Option<Timestamp>,
}

impl Service {
    /// How long an active service has run at `now`: now minus its
    /// active-enter time, never below zero. `None` when it isn't active or
    /// the time is unknown. sb-go computed it from the monotonic timestamp
    /// and `/proc/uptime`; the wall-clock timestamp gives the same value in
    /// one step (host spec, difference 9).
    #[must_use]
    pub fn runtime(&self, now: Timestamp) -> Option<Duration> {
        if self.active != "active" {
            return None;
        }
        let since = now.duration_since(self.active_enter?);
        Some(Duration::try_from(since).unwrap_or(Duration::ZERO))
    }
}

/// Which matched services' timestamps and timer next runs are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timed {
    /// Every one: the log picker shows when a failed or stopped one
    /// changed state (tui spec).
    All,
    /// The active ones: reads both timestamps for active services and
    /// timer next runs for every service with a timer.
    Active,
    /// Runtime display (motd): reads `ActiveEnterTimestamp` only for active
    /// services (skipping `StateChangeTimestamp`), and reads timer next runs
    /// only for non-active services with a timer.
    Runtime,
}

/// The service list couldn't be read, in sb-go's words (one text for the
/// whole list, host spec difference 6).
#[derive(Debug, thiserror::Error)]
#[error("failed to list systemd services: {cause}")]
pub struct ServicesError {
    cause: String,
}

/// systemd over the system bus, as the service list asks it.
#[derive(Debug, Clone)]
pub struct Systemd {
    bus: Bus,
    timeout: Duration,
}

impl Default for Systemd {
    fn default() -> Self {
        Self::new()
    }
}

impl Systemd {
    /// The system bus, each round limited to 10 s.
    #[must_use]
    pub fn new() -> Self {
        Self {
            bus: Bus::default(),
            timeout: TIMEOUT,
        }
    }

    /// Ask the bus `bus` instead (tests: sb-host's `bus::testing`).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_bus(mut self, bus: Bus) -> Self {
        self.bus = bus;
        self
    }

    /// Each round's limit instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.timeout = limit;
        self
    }

    /// The services `filters` match, sorted by name, without duplicates,
    /// each with both timestamps ([`Systemd::services_timed`] with
    /// [`Timed::All`]).
    ///
    /// # Errors
    ///
    /// As [`Systemd::services_timed`].
    pub async fn services(
        &self,
        filters: &[Filter],
        token: &CancellationToken,
    ) -> Result<Vec<Service>, ServicesError> {
        self.services_timed(filters, Timed::All, token).await
    }

    /// The services `filters` match, sorted by name, without duplicates,
    /// with timestamps and timer next runs as `timed` selects.
    ///
    /// - Loaded units come from `ListUnitsByPatterns`, `not-found` ones
    ///   dropped; unit files systemd hasn't loaded (a disabled leftover)
    ///   from `ListUnitFilesByPatterns`, as `inactive`/`dead`. These are
    ///   the calls of `systemctl list-units --all` and `list-unit-files`
    ///   (systemd's src/systemctl/systemctl-list-units.c), with no state
    ///   filter (`[]`).
    /// - A timer is `<name>.timer` from the same listing; its next run is
    ///   `list-timers`' (`calc_next_elapse`), for each unit its
    ///   `Triggers` names, as `list-timers`' `activates` (skipped for active
    ///   services under [`Timed::Runtime`]).
    /// - Timestamps are the `Unit` properties of the matched units `timed`
    ///   selects (`ActiveEnterTimestamp` only under [`Timed::Runtime`], both
    ///   under [`Timed::All`] and [`Timed::Active`]), read on the paths the
    ///   listing gave; a unit only on disk has none (systemctl's `show` gave
    ///   `n/a`).
    ///
    /// Both listings are scoped by the filters' patterns ([`Filter`]'s
    /// `<prefix>*` and exact names, as `.service` and `.timer` units), as
    /// sb-go lists each filter's pattern and never every unit: an
    /// unscoped unit-file listing reads every unit file on the host, about
    /// a second on a server with a few hundred. The match then runs again
    /// on what came back. No filter lists nothing.
    ///
    /// The round of listings, the connection included, and then the
    /// round of properties each run their calls at once on one connection
    /// (`tokio::join!`, <https://docs.rs/tokio/1.54.1/tokio/macro.join.html>,
    /// and sb-host's `bus::bounded`, 16 calls in flight at most),
    /// each round within the limit: at most two limits. Cancelling
    /// `token` ends either.
    ///
    /// # Errors
    ///
    /// [`ServicesError`] when the bus can't be reached, or a listing fails,
    /// is interrupted or isn't answered in time. A property that can't be
    /// read leaves its field empty instead, as sb-go ignores `show`'s and
    /// `list-timers`' errors; the run log gets why. So does a cancel that
    /// comes after both listings have answered: the list returns without
    /// next runs or times, and a caller that cancelled drops it.
    pub async fn services_timed(
        &self,
        filters: &[Filter],
        timed: Timed,
        token: &CancellationToken,
    ) -> Result<Vec<Service>, ServicesError> {
        // No pattern would list every unit.
        if filters.is_empty() {
            return Ok(Vec::new());
        }
        let (connection, units, files) = self
            .list(filters, token)
            .await
            .map_err(|cause| ServicesError { cause })?;
        let mut found = matched(filters, &units, &files);
        let paths: HashMap<&str, &OwnedObjectPath> = units
            .iter()
            .filter(|row| row.load != "not-found")
            .map(|row| (row.unit.as_str(), &row.path))
            .collect();
        let path = |unit: String| paths.get(unit.as_str()).copied();
        let asked: Vec<(&str, &OwnedObjectPath)> = found
            .values()
            .filter(|service| timed == Timed::All || service.active == "active")
            .filter_map(|service| {
                Some((
                    service.name.as_str(),
                    path(format!("{}.service", service.name))?,
                ))
            })
            .collect();
        let timers: Vec<&OwnedObjectPath> = found
            .values()
            .filter(|service| {
                service.timer.is_some() && (timed != Timed::Runtime || service.active != "active")
            })
            .filter_map(|service| path(format!("{}.timer", service.name)))
            .collect();
        let read_state_change = timed != Timed::Runtime;
        match self
            .read(&connection, &asked, &timers, read_state_change, token)
            .await
        {
            Ok((stamps, next_runs)) => {
                for (name, service) in &mut found {
                    if let Some(&(active_enter, state_change)) = stamps.get(name) {
                        service.active_enter = active_enter;
                        service.state_change = state_change;
                    }
                    if let Some(timer) = service.timer.as_mut() {
                        timer.next = next_runs.get(name).copied();
                    }
                }
            }
            Err(cause) => tracing::info!(cause, "systemd service times and next runs not read"),
        }
        tracing::info!(count = found.len(), "systemd services listed");
        Ok(found.into_values().collect())
    }

    /// The first round: the connection, then both listings at once, the
    /// unit rows and the unit-file rows (a file's name the last part of
    /// its path).
    async fn list(
        &self,
        filters: &[Filter],
        token: &CancellationToken,
    ) -> Result<(zbus::Connection, Vec<UnitRow>, Vec<UnitFileRow>), String> {
        let mut unit_patterns = Vec::with_capacity(filters.len() * 2);
        let mut file_patterns = Vec::with_capacity(filters.len());
        for filter in filters {
            unit_patterns.push(filter.pattern(".service"));
            unit_patterns.push(filter.pattern(".timer"));
            file_patterns.push(filter.pattern(".service"));
        }
        let (connection, units, files) = round(self.timeout, token, async {
            let connection = self.bus.connect().await?;
            let manager = ManagerProxy::builder(&connection)
                .cache_properties(CacheProperties::No)
                .build()
                .await
                .map_err(|err| format!("systemd's manager: {err}"))?;
            let (units, files) = tokio::join!(
                manager.list_units_by_patterns(Vec::new(), unit_patterns),
                manager.list_unit_files_by_patterns(Vec::new(), file_patterns),
            );
            let units = units.map_err(|err| format!("ListUnitsByPatterns: {err}"))?;
            let files = files.map_err(|err| format!("ListUnitFilesByPatterns: {err}"))?;
            Ok((connection, units, files))
        })
        .await?;
        let units = units
            .into_iter()
            .map(|row| UnitRow {
                unit: row.0,
                load: row.2,
                active: row.3,
                sub: row.4,
                path: row.6,
            })
            .collect();
        let files = files
            .into_iter()
            .map(|(path, state)| UnitFileRow {
                unit_file: path.rsplit('/').next().unwrap_or_default().to_string(),
                state,
            })
            .collect();
        Ok((connection, units, files))
    }

    /// The second round, all at once: the `asked` units' times by service
    /// name, and the `timers`' next runs by the service each triggers.
    async fn read(
        &self,
        connection: &zbus::Connection,
        asked: &[(&str, &OwnedObjectPath)],
        timers: &[&OwnedObjectPath],
        read_state_change: bool,
        token: &CancellationToken,
    ) -> Result<(HashMap<String, Times>, HashMap<String, Timestamp>), String> {
        let (stamps, nexts, monotonic) = round(self.timeout, token, async {
            let stamps = bounded(
                asked
                    .iter()
                    .map(|(name, path)| unit_times(connection, name, path, read_state_change))
                    .collect(),
            );
            let nexts = bounded(
                timers
                    .iter()
                    .map(|path| next_run(connection, path))
                    .collect(),
            );
            let (stamps, nexts) = tokio::join!(stamps, nexts);
            Ok((stamps, nexts, monotonic_now()))
        })
        .await?;
        let now = (micros(Timestamp::now()), monotonic);
        let next_runs = nexts
            .into_iter()
            .flatten()
            .flat_map(|(triggers, next)| {
                let at = from_micros(calc_next_elapse(now, next));
                triggers
                    .into_iter()
                    .filter_map(move |unit| Some((unit.strip_suffix(".service")?.to_string(), at?)))
            })
            .collect();
        Ok((stamps.into_iter().flatten().collect(), next_runs))
    }
}

/// The services `filters` match, with [`Systemd::new`].
///
/// # Errors
///
/// As [`Systemd::services`].
pub async fn services(
    filters: &[Filter],
    token: &CancellationToken,
) -> Result<Vec<Service>, ServicesError> {
    Systemd::new().services(filters, token).await
}

/// One row of `ListUnitsByPatterns`, the parts the list reads.
#[derive(Debug)]
struct UnitRow {
    unit: String,
    load: String,
    active: String,
    sub: String,
    path: OwnedObjectPath,
}

/// One row of `ListUnitFilesByPatterns`: the unit file's name (the last
/// part of its path) and state.
#[derive(Debug)]
struct UnitFileRow {
    unit_file: String,
    state: String,
}

/// The active-enter and state-change times.
type Times = (Option<Timestamp>, Option<Timestamp>);

/// `name`'s `Unit` timestamps on `path` (`ActiveEnterTimestamp`, plus
/// `StateChangeTimestamp` when `read_state_change` is true), or none when
/// a read fails (logged).
async fn unit_times(
    connection: &zbus::Connection,
    name: &str,
    path: &OwnedObjectPath,
    read_state_change: bool,
) -> Option<(String, Times)> {
    let read = async {
        let unit = UnitProxy::builder(connection)
            .path(path)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        if read_state_change {
            let (active_enter, state_change) =
                tokio::join!(unit.active_enter_timestamp(), unit.state_change_timestamp());
            zbus::Result::Ok((from_micros(active_enter?), from_micros(state_change?)))
        } else {
            let active_enter = unit.active_enter_timestamp().await?;
            zbus::Result::Ok((from_micros(active_enter), None))
        }
    };
    match read.await {
        Ok(times) => Some((name.to_string(), times)),
        Err(err) => {
            tracing::info!(unit = name, error = %err, "systemd service times not read");
            None
        }
    }
}

/// A timer's triggered units and its next elapse (realtime, monotonic),
/// or none when they can't be read (logged).
async fn next_run(
    connection: &zbus::Connection,
    path: &OwnedObjectPath,
) -> Option<(Vec<String>, (u64, u64))> {
    let read = async {
        let unit = UnitProxy::builder(connection)
            .path(path)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let timer = TimerProxy::builder(connection)
            .path(path)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let (triggers, realtime, monotonic) = tokio::join!(
            unit.triggers(),
            timer.next_elapse_u_sec_realtime(),
            timer.next_elapse_u_sec_monotonic(),
        );
        zbus::Result::Ok((triggers?, (realtime?, monotonic?)))
    };
    match read.await {
        Ok(next) => Some(next),
        Err(err) => {
            tracing::info!(timer = path.as_str(), error = %err, "systemd timer not read");
            None
        }
    }
}

/// `CLOCK_MONOTONIC` in microseconds: systemd's monotonic clock, which
/// `NextElapseUSecMonotonic` is on (rustix's `clock_gettime`,
/// <https://docs.rs/rustix/1.1.6/rustix/time/fn.clock_gettime.html>).
/// The `Timespec` becomes a `Duration` through rustix's `TryFrom`
/// (<https://docs.rs/rustix/1.1.6/rustix/time/type.Timespec.html>).
fn monotonic_now() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    Duration::try_from(now)
        .ok()
        .and_then(|since| u64::try_from(since.as_micros()).ok())
        .unwrap_or(0)
}

/// `t` in microseconds since the epoch, 0 before it.
fn micros(t: Timestamp) -> u64 {
    u64::try_from(t.as_microsecond()).unwrap_or(0)
}

/// systemd's `timestamp_is_set`: neither 0 nor `USEC_INFINITY`.
fn is_set(usec: u64) -> bool {
    usec > 0 && usec != u64::MAX
}

/// systemctl's `calc_next_elapse` (src/systemctl/systemctl-list-units.c,
/// the same at v249, v255 and v259:
/// <https://github.com/systemd/systemd/blob/v255/src/systemctl/systemctl-list-units.c>):
/// with `next`'s monotonic time set, `now`'s realtime moved by the
/// distance between the two monotonic times, and the earlier of that and
/// `next`'s realtime when that is set; else `next`'s realtime. `now` and
/// `next` are (realtime, monotonic) microseconds; saturating where C's
/// unsigned arithmetic would wrap.
fn calc_next_elapse(now: (u64, u64), next: (u64, u64)) -> u64 {
    let (now_realtime, now_monotonic) = now;
    let (next_realtime, next_monotonic) = next;
    if !is_set(next_monotonic) {
        return next_realtime;
    }
    let converted = if next_monotonic > now_monotonic {
        now_realtime.saturating_add(next_monotonic - now_monotonic)
    } else {
        now_realtime.saturating_sub(now_monotonic - next_monotonic)
    };
    if is_set(next_realtime) {
        converted.min(next_realtime)
    } else {
        converted
    }
}

/// The matched services by name, before their times and their timers'
/// next runs. sb-go's rules: a `not-found` unit is dropped (its unit file
/// too, if a listing still names one), and a name nothing loaded or on
/// disk matches isn't there.
fn matched(
    filters: &[Filter],
    units: &[UnitRow],
    files: &[UnitFileRow],
) -> BTreeMap<String, Service> {
    let wanted = |name: &str| filters.iter().any(|filter| filter.matches(name));
    let file_state: HashMap<&str, &str> = files
        .iter()
        .filter_map(|row| Some((row.unit_file.strip_suffix(".service")?, row.state.as_str())))
        .collect();
    // An alias's file (`state: alias`) names another unit, which
    // the unit listing lists under its own name: no service of its own, as
    // sb-go's pattern lists match the primary name only.
    let unloaded = files
        .iter()
        .filter(|row| row.state != "alias")
        .filter_map(|row| row.unit_file.strip_suffix(".service"));
    let timer_units: HashMap<&str, &UnitRow> = units
        .iter()
        .filter(|row| row.load != "not-found")
        .filter_map(|row| Some((row.unit.strip_suffix(".timer")?, row)))
        .collect();
    let service = |name: &str, active: &str, sub: &str| Service {
        name: name.to_string(),
        active: active.to_string(),
        sub: sub.to_string(),
        unit_file_state: file_state.get(name).map(|state| (*state).to_string()),
        active_enter: None,
        state_change: None,
        timer: timer_units.get(name).map(|timer| Timer {
            active: timer.active.clone(),
            sub: timer.sub.clone(),
            next: None,
        }),
    };

    let mut listed = HashSet::new();
    let mut found = BTreeMap::new();
    for row in units {
        let Some(name) = row.unit.strip_suffix(".service") else {
            continue;
        };
        listed.insert(name);
        if row.load != "not-found" && wanted(name) {
            found.insert(name.to_string(), service(name, &row.active, &row.sub));
        }
    }
    for name in unloaded {
        if !listed.contains(name) && wanted(name) {
            found.insert(name.to_string(), service(name, "inactive", "dead"));
        }
    }
    found
}

/// A D-Bus time: microseconds since the epoch (systemd's `usec_t`), 0 and
/// `USEC_INFINITY` meaning none.
fn from_micros(micros: u64) -> Option<Timestamp> {
    if micros == 0 {
        return None;
    }
    Timestamp::from_microsecond(i64::try_from(micros).ok()?).ok()
}

/// sb-go's `FormatDuration`: `Ns`, `Nm Ns`, `Nh Nm` or `Nd Nh`, a zero
/// minor unit left out, whole units only.
#[must_use]
pub fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    let (minute, hour, day) = (60, 60 * 60, 24 * 60 * 60);
    let (major, minor, units) = if secs < minute {
        return format!("{secs}s");
    } else if secs < hour {
        (secs / minute, secs % minute, ("m", "s"))
    } else if secs < day {
        (secs / hour, secs / minute % 60, ("h", "m"))
    } else {
        (secs / day, secs / hour % 24, ("d", "h"))
    };
    if minor > 0 {
        format!("{major}{} {minor}{}", units.0, units.1)
    } else {
        format!("{major}{}", units.0)
    }
}

/// sb-go's `formatNextIn`: how long until `next` at `now`; `soon` for a
/// run already due, empty for an unknown time.
#[must_use]
pub fn format_next_in(next: Option<Timestamp>, now: Timestamp) -> String {
    let Some(next) = next else {
        return String::new();
    };
    let left = next.duration_since(now);
    if left <= SignedDuration::ZERO {
        return "soon".to_string();
    }
    format_duration(Duration::try_from(left).unwrap_or(Duration::ZERO))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::bus::testing::{FakeBus, Unit, World};

    fn at(text: &str) -> Timestamp {
        text.parse().expect("timestamp")
    }

    fn usec(text: &str) -> u64 {
        u64::try_from(at(text).as_microsecond()).expect("after the epoch")
    }

    /// An invented host: Saltbox's managed services in each state sb-go
    /// shows (running, failed, restarting, exited, a timer's job), Docker,
    /// a configured `other`, a unit gone from disk (`not-found`), a
    /// disabled leftover on disk only, an alias's file, and units no
    /// filter matches.
    fn world() -> World {
        let started = usec("2026-01-15T10:00:29Z");
        let up = |name: &str, active: &str, sub: &str| Unit {
            active_enter: started,
            state_change: started,
            ..Unit::new(name, active, sub)
        };
        let mut job_timer = Unit::new("saltbox_managed_job.timer", "active", "waiting");
        job_timer.triggers = vec!["saltbox_managed_job.service".into()];
        job_timer.next_realtime = usec("2026-01-16T00:00:00Z");
        let mut gone = Unit::new("saltbox_managed_gone.service", "inactive", "dead");
        gone.load = "not-found".into();
        let files = [
            ("docker", "static"),
            ("other", "static"),
            ("procps", "alias"),
            ("saltbox_managed_crash", "static"),
            ("saltbox_managed_job", "static"),
            ("saltbox_managed_left", "disabled"),
            ("saltbox_managed_once", "static"),
            ("saltbox_managed_restart", "static"),
            ("saltbox_managed_web", "enabled"),
            ("ssh", "enabled"),
        ];
        World {
            units: vec![
                up("docker.service", "active", "running"),
                up("other.service", "active", "running"),
                up("saltbox_managed_crash.service", "failed", "failed"),
                gone,
                Unit::new("saltbox_managed_job.service", "inactive", "dead"),
                job_timer,
                up("saltbox_managed_once.service", "active", "exited"),
                up(
                    "saltbox_managed_restart.service",
                    "activating",
                    "auto-restart",
                ),
                up("saltbox_managed_web.service", "active", "running"),
                up("ssh.service", "active", "running"),
                up("systemd-sysctl.service", "active", "exited"),
            ],
            files: files
                .iter()
                .map(|(name, state)| {
                    (
                        format!("/usr/lib/systemd/system/{name}.service"),
                        (*state).into(),
                    )
                })
                .collect(),
            ..World::default()
        }
    }

    fn systemd(bus: &FakeBus) -> Systemd {
        Systemd::new().with_bus(bus.bus())
    }

    async fn list(bus: &FakeBus, filters: &[Filter]) -> Result<Vec<Service>, ServicesError> {
        systemd(bus)
            .services(filters, &CancellationToken::new())
            .await
    }

    fn by<'a>(found: &'a [Service], name: &str) -> &'a Service {
        found.iter().find(|s| s.name == name).expect(name)
    }

    #[tokio::test]
    async fn the_managed_services_and_docker_are_listed() {
        let bus = FakeBus::start(world());
        let found = list(&bus, &default_filters()).await.expect("list");
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "docker",
                "saltbox_managed_crash",
                "saltbox_managed_job",
                "saltbox_managed_left",
                "saltbox_managed_once",
                "saltbox_managed_restart",
                "saltbox_managed_web",
            ]
        );
        let states = |s: &Service| (s.active.clone(), s.sub.clone(), s.unit_file_state.clone());
        let state = |a: &str, b: &str, c: &str| (a.into(), b.into(), Some(c.to_string()));
        assert_eq!(
            states(by(&found, "docker")),
            state("active", "running", "static")
        );
        assert_eq!(
            states(by(&found, "saltbox_managed_restart")),
            state("activating", "auto-restart", "static")
        );
        assert_eq!(
            states(by(&found, "saltbox_managed_web")),
            state("active", "running", "enabled")
        );
        // The disabled leftover, never loaded: from the unit files, no times.
        let left = by(&found, "saltbox_managed_left");
        assert_eq!(states(left), state("inactive", "dead", "disabled"));
        assert_eq!(
            (left.active_enter, left.state_change, &left.timer),
            (None, None, &None)
        );
        // The timer: its state from the listing, its next run its own.
        let job = by(&found, "saltbox_managed_job");
        assert_eq!(
            job.timer,
            Some(Timer {
                active: "active".into(),
                sub: "waiting".into(),
                next: Some(at("2026-01-16T00:00:00Z")),
            })
        );
        assert_eq!(job.active_enter, None);
        let web = by(&found, "saltbox_managed_web");
        assert_eq!(web.active_enter, Some(at("2026-01-15T10:00:29Z")));
        assert_eq!(web.state_change, Some(at("2026-01-15T10:00:29Z")));
        assert_eq!(web.timer, None);
        // The listings are systemctl's calls, scoped by the filters'
        // patterns, with no state filter.
        let calls = bus.calls();
        assert!(
            calls.contains(
                &"ListUnitsByPatterns [] [\"saltbox_managed_*.service\", \"saltbox_managed_*.timer\", \
                  \"docker.service\", \"docker.timer\"]"
                    .to_string()
            ),
            "{calls:?}"
        );
        assert!(
            calls.contains(
                &"ListUnitFilesByPatterns [] [\"saltbox_managed_*.service\", \"docker.service\"]"
                    .to_string()
            ),
            "{calls:?}"
        );
    }

    /// A filter's pattern matches the filter's text literally under
    /// systemd's `FNM_NOESCAPE`: `\\` as it is, `*`, `?` and `[` in
    /// brackets (see `Filter::pattern`).
    #[test]
    fn patterns_escape_fnmatch_specials() {
        assert_eq!(
            Filter::Prefix("saltbox_managed_".into()).pattern(".timer"),
            "saltbox_managed_*.timer"
        );
        assert_eq!(
            Filter::Exact(r"a\x2db*c?[d]".into()).pattern(".service"),
            r"a\x2db[*]c[?][[]d].service"
        );
        // An escaped instance name, as motd.yml may configure, as it is.
        assert_eq!(
            Filter::Exact(r"openvpn-client@my\x2dvpn".into()).pattern(".service"),
            r"openvpn-client@my\x2dvpn.service"
        );
    }

    /// No filter: no call (an unscoped listing), nothing found, and no
    /// bus needed.
    #[tokio::test]
    async fn no_filter_lists_nothing() {
        let found = Systemd::new()
            .with_bus(Bus::at("unix:path=/nonexistent/bus"))
            .services(&[], &CancellationToken::new())
            .await
            .expect("list");
        assert_eq!(found, []);
    }

    #[tokio::test]
    async fn configured_names_are_added_and_unknown_ones_left_out() {
        let bus = FakeBus::start(world());
        let filters = with_additional(&["other.service", "nothing-here"]);
        let found = list(&bus, &filters).await.expect("list");
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"other"), "{names:?}");
        assert!(!names.contains(&"nothing-here"), "{names:?}");
        assert!(!names.contains(&"saltbox_managed_gone"), "{names:?}");
        assert!(!names.contains(&"ssh"), "{names:?}");
        let calls = bus.calls();
        assert!(
            calls.iter().any(|call| call.starts_with("ListUnitsByPatterns")
                && call.ends_with("\"other.service\", \"other.timer\", \"nothing-here.service\", \"nothing-here.timer\"]")),
            "{calls:?}"
        );
    }

    /// procps.service is an alias (of systemd-sysctl.service on each
    /// release): the unit files name it, the unit listing doesn't.
    #[tokio::test]
    async fn an_alias_unit_file_is_no_service_of_its_own() {
        let bus = FakeBus::start(world());
        let found = list(&bus, &with_additional(&["procps"]))
            .await
            .expect("list");
        assert!(found.iter().all(|s| s.name != "procps"));
    }

    #[tokio::test]
    async fn a_failed_listing_is_the_error_with_its_cause() {
        for listing in ["ListUnitsByPatterns", "ListUnitFilesByPatterns"] {
            let mut world = world();
            world.failing.insert(listing.into());
            let bus = FakeBus::start(world);
            let text = list(&bus, &default_filters())
                .await
                .expect_err("failed")
                .to_string();
            assert!(
                text.starts_with(&format!("failed to list systemd services: {listing}: ")),
                "{text}"
            );
            assert!(text.contains("failed (fake)"), "{text}");
        }
    }

    /// No bus (dbus stopped, its socket gone or refusing): the error
    /// names the connection.
    #[tokio::test]
    async fn no_bus_is_the_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let address = format!("unix:path={}", dir.path().join("none").display());
        let error = Systemd::new()
            .with_bus(Bus::at(address))
            .services(&default_filters(), &CancellationToken::new())
            .await
            .expect_err("no bus");
        assert!(
            error
                .to_string()
                .starts_with("failed to list systemd services: connect to the system bus: "),
            "{error}"
        );
    }

    /// A property that can't be read leaves its fields empty, the list
    /// still read.
    #[tokio::test]
    async fn failed_times_and_timers_leave_their_fields_empty() {
        let mut world = world();
        world.failing.insert("ActiveEnterTimestamp".into());
        world.failing.insert("NextElapseUSecRealtime".into());
        let bus = FakeBus::start(world);
        let found = list(&bus, &default_filters()).await.expect("list");
        let job = by(&found, "saltbox_managed_job");
        assert_eq!(job.timer.as_ref().map(|t| t.next), Some(None));
        assert!(
            found
                .iter()
                .all(|s| s.active_enter.is_none() && s.state_change.is_none())
        );
    }

    /// A timer is read only for a matched service that has one.
    #[tokio::test]
    async fn timers_are_read_only_for_a_matched_timer() {
        let bus = FakeBus::start(world());
        let found = list(&bus, &[Filter::Exact("docker".into())])
            .await
            .expect("list");
        assert_eq!(found.len(), 1);
        assert!(found[0].active_enter.is_some());
        assert!(
            bus.calls()
                .iter()
                .all(|call| !call.starts_with("NextElapse"))
        );
        let found = list(&bus, &[Filter::Exact("saltbox_managed_job".into())])
            .await
            .expect("list");
        assert_eq!(
            found[0].timer.as_ref().and_then(|timer| timer.next),
            Some(at("2026-01-16T00:00:00Z"))
        );
        let calls = bus.calls();
        assert!(
            calls.contains(&"NextElapseUSecMonotonic saltbox_managed_job.timer".to_string()),
            "{calls:?}"
        );
        assert!(
            calls.contains(&"Triggers saltbox_managed_job.timer".to_string()),
            "{calls:?}"
        );
    }

    /// A timer's next run goes to each unit it triggers, as `list-timers`'
    /// `activates`; one with no next run has none.
    #[tokio::test]
    async fn a_timers_next_run_is_for_the_units_it_triggers() {
        let mut world = world();
        let mut other = Unit::new("other.timer", "active", "waiting");
        other.triggers = vec!["docker.service".into()];
        other.next_realtime = usec("2026-01-17T00:00:00Z");
        let mut none = Unit::new("saltbox_managed_once.timer", "active", "waiting");
        none.triggers = vec!["saltbox_managed_once.service".into()];
        world.units.extend([other, none]);
        let bus = FakeBus::start(world);
        let found = list(&bus, &with_additional(&["other"]))
            .await
            .expect("list");
        // other.timer triggers docker, not other.
        assert_eq!(
            by(&found, "other").timer.as_ref().and_then(|t| t.next),
            None
        );
        assert_eq!(by(&found, "docker").timer, None);
        let once = by(&found, "saltbox_managed_once")
            .timer
            .as_ref()
            .expect("a timer");
        assert_eq!(once.next, None);
    }

    /// With [`Timed::Active`] the times are read for the active services
    /// alone, and not at all when none is; the rest keep no times.
    #[tokio::test]
    async fn timed_active_reads_the_active_services_times_only() {
        let bus = FakeBus::start(world());
        let token = CancellationToken::new();
        let systemd = systemd(&bus);
        let found = systemd
            .services_timed(&default_filters(), Timed::Active, &token)
            .await
            .expect("list");
        let active_reads: Vec<String> = bus
            .calls()
            .into_iter()
            .filter(|call| call.starts_with("ActiveEnterTimestamp"))
            .collect();
        let all = systemd
            .services(&default_filters(), &token)
            .await
            .expect("list");
        assert_eq!(found.len(), 7);
        for (active, every) in found.iter().zip(&all) {
            assert_eq!(active.name, every.name);
            assert_eq!(active.timer, every.timer, "{}", active.name);
            if active.active == "active" {
                assert_eq!(active, every);
                assert!(active.active_enter.is_some(), "{}", active.name);
            } else {
                assert_eq!((active.active_enter, active.state_change), (None, None));
            }
        }
        assert!(
            all.iter()
                .any(|s| s.active != "active" && s.state_change.is_some())
        );
        let mut active_reads = active_reads;
        active_reads.sort();
        assert_eq!(
            active_reads,
            [
                "ActiveEnterTimestamp docker.service",
                "ActiveEnterTimestamp saltbox_managed_once.service",
                "ActiveEnterTimestamp saltbox_managed_web.service",
            ]
        );
        let before = bus.calls().len();
        let none = systemd
            .services_timed(
                &[Filter::Exact("saltbox_managed_crash".into())],
                Timed::Active,
                &token,
            )
            .await
            .expect("list");
        assert_eq!(none.len(), 1);
        assert_eq!(bus.calls().len(), before + 2, "the two listings alone");
    }

    /// With [`Timed::Runtime`], `ActiveEnterTimestamp` is read for active
    /// services alone (never `StateChangeTimestamp`), and timer next runs
    /// are read only for non-active services with timers.
    #[tokio::test]
    async fn timed_runtime_reads_active_enter_and_inactive_timers_only() {
        let mut world = world();
        let mut active_timer = Unit::new("saltbox_managed_once.timer", "active", "waiting");
        active_timer.triggers = vec!["saltbox_managed_once.service".into()];
        active_timer.next_realtime = usec("2026-01-17T00:00:00Z");
        world.units.push(active_timer);
        let bus = FakeBus::start(world);
        let token = CancellationToken::new();
        let systemd = systemd(&bus);
        let found = systemd
            .services_timed(&default_filters(), Timed::Runtime, &token)
            .await
            .expect("list");
        let calls = bus.calls();
        assert!(
            !calls
                .iter()
                .any(|call| call.starts_with("StateChangeTimestamp")),
            "unexpected StateChangeTimestamp RPCs: {calls:?}"
        );
        assert!(
            !calls
                .iter()
                .any(|call| call.contains("saltbox_managed_once.timer")),
            "unexpected timer RPCs for active service: {calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|call| call.contains("saltbox_managed_job.timer")),
            "expected timer RPCs for inactive service: {calls:?}"
        );
        for service in &found {
            assert_eq!(service.state_change, None, "{}", service.name);
            if service.active == "active" {
                assert!(service.active_enter.is_some(), "{}", service.name);
                if let Some(timer) = &service.timer {
                    assert_eq!(timer.next, None, "{}", service.name);
                }
            } else {
                assert_eq!(service.active_enter, None, "{}", service.name);
            }
        }
        assert!(
            by(&found, "saltbox_managed_job")
                .timer
                .as_ref()
                .and_then(|t| t.next)
                .is_some()
        );
    }

    #[tokio::test]
    async fn no_match_reads_no_property() {
        let bus = FakeBus::start(World::default());
        let found = list(&bus, &default_filters()).await.expect("list");
        assert_eq!(found, []);
        assert_eq!(bus.calls().len(), 2, "{:?}", bus.calls());
    }

    /// Hung property reads end at the round's limit, all at once, so the
    /// call takes at most two limits with the listings; it still lists
    /// the services, with no times and no next run.
    #[tokio::test]
    async fn hung_property_reads_end_at_the_limit() {
        let mut world = world();
        world.hanging.insert("ActiveEnterTimestamp".into());
        world.hanging.insert("NextElapseUSecRealtime".into());
        let bus = FakeBus::start(world);
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let found = systemd(&bus)
            .with_timeout(limit)
            .services(&default_filters(), &CancellationToken::new())
            .await
            .expect("listed despite the hung reads");
        let took = start.elapsed();
        assert_eq!(found.len(), 7);
        assert!(
            found
                .iter()
                .all(|s| (s.active_enter, s.state_change) == (None, None))
        );
        let job = by(&found, "saltbox_managed_job");
        assert_eq!(job.timer.as_ref().and_then(|timer| timer.next), None);
        assert!(took >= limit, "{took:?}");
        assert!(took < 2 * limit, "{took:?}");
    }

    /// A hung listing is the error, at the limit.
    #[tokio::test]
    async fn a_hung_listing_is_the_error_at_the_limit() {
        let mut world = world();
        world.hanging.insert("ListUnitFilesByPatterns".into());
        let bus = FakeBus::start(world);
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let error = systemd(&bus)
            .with_timeout(limit)
            .services(&default_filters(), &CancellationToken::new())
            .await
            .expect_err("hung");
        assert!(start.elapsed() >= limit);
        assert_eq!(
            error.to_string(),
            "failed to list systemd services: the system bus didn't answer within 1s"
        );
    }

    #[tokio::test]
    async fn cancelling_ends_the_call() {
        let mut world = world();
        world.hanging.insert("ListUnitsByPatterns".into());
        let bus = FakeBus::start(world);
        let token = CancellationToken::new();
        let cancel = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.cancel();
        });
        let start = Instant::now();
        let error = systemd(&bus)
            .services(&default_filters(), &token)
            .await
            .expect_err("interrupted");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        assert!(error.to_string().contains("was interrupted"), "{error}");
    }

    /// systemctl's `calc_next_elapse`, on invented times: a monotonic next
    /// elapse moves the realtime now by its distance from the monotonic
    /// now, either way, and the earlier of it and a realtime one wins;
    /// without one, the realtime one as it is. 0 and `UINT64_MAX` are
    /// unset.
    #[test]
    fn the_next_elapse_is_systemctls() {
        let now = (1_000_000_000, 5_000);
        assert_eq!(calc_next_elapse(now, (1_000_900_000, 0)), 1_000_900_000);
        assert_eq!(
            calc_next_elapse(now, (1_000_900_000, u64::MAX)),
            1_000_900_000
        );
        assert_eq!(calc_next_elapse(now, (0, 0)), 0);
        assert_eq!(calc_next_elapse(now, (0, 7_000)), 1_000_002_000);
        assert_eq!(calc_next_elapse(now, (u64::MAX, 7_000)), 1_000_002_000);
        assert_eq!(calc_next_elapse(now, (0, 4_000)), 999_999_000);
        assert_eq!(calc_next_elapse(now, (0, 5_000)), 1_000_000_000);
        assert_eq!(calc_next_elapse(now, (1_000_001_000, 7_000)), 1_000_001_000);
        assert_eq!(calc_next_elapse(now, (1_000_003_000, 7_000)), 1_000_002_000);
        // Where C would wrap, the ends.
        assert_eq!(calc_next_elapse((10, 5_000), (0, 1)), 0);
        assert_eq!(calc_next_elapse((u64::MAX - 1, 1), (0, 9)), u64::MAX);
    }

    /// A timer whose monotonic next elapse is set reads as the wall time
    /// it comes to, through the bus.
    #[tokio::test]
    async fn a_monotonic_next_elapse_reads_as_its_wall_time() {
        let mut world = world();
        let timer = world
            .units
            .iter_mut()
            .find(|unit| unit.name == "saltbox_managed_job.timer")
            .expect("the timer");
        timer.next_realtime = 0;
        // An hour from the monotonic now.
        timer.next_monotonic = monotonic_now() + 3_600_000_000;
        let bus = FakeBus::start(world);
        let before = Timestamp::now();
        let found = list(&bus, &default_filters()).await.expect("list");
        let next = by(&found, "saltbox_managed_job")
            .timer
            .as_ref()
            .and_then(|timer| timer.next)
            .expect("a next run");
        let left = next.duration_since(before);
        assert!(
            left > SignedDuration::from_secs(3590) && left <= SignedDuration::from_secs(3600),
            "{left:?}"
        );
    }

    #[test]
    fn the_monotonic_clock_moves_on() {
        let first = monotonic_now();
        assert!(first > 0);
        assert!(monotonic_now() >= first);
        assert_eq!(micros(Timestamp::UNIX_EPOCH), 0);
        assert_eq!(micros(at("1969-12-31T23:59:59Z")), 0);
        assert_eq!(micros(at("1970-01-01T00:00:01Z")), 1_000_000);
    }

    fn row(unit: &str, load: &str, active: &str, sub: &str) -> UnitRow {
        UnitRow {
            unit: unit.into(),
            load: load.into(),
            active: active.into(),
            sub: sub.into(),
            path: OwnedObjectPath::try_from("/x").expect("path"),
        }
    }

    #[test]
    fn a_not_found_unit_is_dropped_even_if_a_file_is_listed() {
        let units = [row(
            "saltbox_managed_x.service",
            "not-found",
            "inactive",
            "dead",
        )];
        let files = [UnitFileRow {
            unit_file: "saltbox_managed_x.service".into(),
            state: "disabled".into(),
        }];
        assert!(matched(&default_filters(), &units, &files).is_empty());
    }

    #[test]
    fn a_not_found_timer_is_no_timer() {
        let units = [
            row("saltbox_managed_x.service", "loaded", "inactive", "dead"),
            row("saltbox_managed_x.timer", "not-found", "inactive", "dead"),
        ];
        let found = matched(&default_filters(), &units, &[]);
        assert_eq!(found["saltbox_managed_x"].timer, None);
        assert_eq!(found["saltbox_managed_x"].unit_file_state, None);
    }

    /// A unit file listed by its path is matched by its name, the last
    /// part.
    #[tokio::test]
    async fn a_unit_file_is_matched_by_the_last_part_of_its_path() {
        let world = World {
            files: vec![(
                "/usr/lib/systemd/system/x/saltbox_managed_deep.service".into(),
                "enabled".into(),
            )],
            ..World::default()
        };
        let bus = FakeBus::start(world);
        let found = list(&bus, &default_filters()).await.expect("list");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "saltbox_managed_deep");
        assert_eq!(found[0].unit_file_state.as_deref(), Some("enabled"));
    }

    /// The fake's own reading of systemctl's tables, which `sb logs`'
    /// tests give it.
    #[tokio::test]
    async fn the_fake_reads_systemctls_tables() {
        let world = World::from_systemctl_json(
            r#"[{"unit":"docker.service","load":"loaded","active":"active","sub":"running","description":"x"}]"#,
            r#"[{"unit_file":"saltbox_managed_a.service","state":"disabled","vendor_preset":null}]"#,
        );
        let bus = FakeBus::start(world);
        let found = list(&bus, &default_filters()).await.expect("list");
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|s| (s.name.as_str(), s.active.as_str()))
            .collect();
        assert_eq!(
            names,
            [("docker", "active"), ("saltbox_managed_a", "inactive")]
        );
    }

    #[test]
    fn micros_of_zero_or_past_i64_are_no_time() {
        assert_eq!(from_micros(0), None);
        assert_eq!(from_micros(u64::MAX), None);
        assert_eq!(
            from_micros(1_768_521_600_000_000),
            Some(at("2026-01-16T00:00:00Z"))
        );
    }

    #[test]
    fn the_default_filters_are_sb_gos() {
        let filters = default_filters();
        let wanted = |name: &str| filters.iter().any(|f| f.matches(name));
        assert!(wanted("saltbox_managed_x"));
        assert!(wanted("docker"));
        assert!(!wanted("dockerd"));
        assert!(!wanted("x_saltbox_managed_"));
    }

    #[test]
    fn additional_names_lose_service_and_skip_empty() {
        let filters = with_additional(&["plex.service", "", ".service", "jellyfin"]);
        assert_eq!(
            filters[2..],
            [
                Filter::Exact("plex".into()),
                Filter::Exact("jellyfin".into())
            ]
        );
    }

    #[test]
    fn durations_read_as_sb_gos() {
        let cases = [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (61, "1m 1s"),
            (3599, "59m 59s"),
            (3600, "1h"),
            (3660, "1h 1m"),
            (3661, "1h 1m"),
            (86_399, "23h 59m"),
            (86_400, "1d"),
            (90_000, "1d 1h"),
            (93_599, "1d 1h"),
            (10 * 86_400 + 23 * 3600, "10d 23h"),
        ];
        for (secs, text) in cases {
            assert_eq!(format_duration(Duration::from_secs(secs)), text, "{secs}");
        }
        assert_eq!(format_duration(Duration::from_millis(59_999)), "59s");
    }

    #[test]
    fn next_runs_read_as_sb_gos() {
        let now = at("2026-11-13T12:00:00Z");
        assert_eq!(format_next_in(None, now), "");
        assert_eq!(format_next_in(Some(now), now), "soon");
        assert_eq!(
            format_next_in(Some(at("2026-11-13T11:00:00Z")), now),
            "soon"
        );
        assert_eq!(
            format_next_in(Some(at("2026-11-13T15:30:00Z")), now),
            "3h 30m"
        );
        assert_eq!(
            format_next_in(Some(at("2026-11-13T12:00:00.5Z")), now),
            "0s"
        );
    }

    #[test]
    fn the_runtime_is_now_minus_the_active_enter_time() {
        let service = Service {
            name: "web".into(),
            active: "active".into(),
            sub: "running".into(),
            unit_file_state: None,
            active_enter: Some(at("2026-11-11T09:00:00Z")),
            state_change: None,
            timer: None,
        };
        let now = at("2026-11-13T12:00:00Z");
        let runtime = service.runtime(now).expect("runtime");
        assert_eq!(format_duration(runtime), "2d 3h");
        // A clock behind the unit's time reads as zero, as sb-go's clamp.
        assert_eq!(
            service.runtime(at("2026-11-10T00:00:00Z")),
            Some(Duration::ZERO)
        );
        let unknown = Service {
            active_enter: None,
            ..service.clone()
        };
        assert_eq!(unknown.runtime(now), None);
        let inactive = Service {
            active: "inactive".into(),
            ..service
        };
        assert_eq!(inactive.runtime(now), None);
    }
}
