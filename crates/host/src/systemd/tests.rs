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
