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

    /// Ask the bus `bus` instead (e.g. a [`Bus::shared`] handle or a test's
    /// `bus::testing::FakeBus`).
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
mod tests;
