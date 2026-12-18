use std::time::Duration;

use sb_host::bus::testing::{FakeBus, Unit, World};
use sb_host::systemd::Timer;

use super::*;

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn service(name: &str, active: &str, sub: &str) -> Service {
    Service {
        name: name.to_string(),
        active: active.to_string(),
        sub: sub.to_string(),
        unit_file_state: None,
        active_enter: None,
        state_change: None,
        timer: None,
    }
}

fn painted() -> Paint {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    Paint::new(&theme, true)
}

const NOW: &str = "2026-11-13T12:00:00Z";

/// sb-go's display names: motd.yml's first, then its defaults, then
/// the prefix cut, then the name as it is; control characters gone.
#[test]
fn display_names_are_sb_gos() {
    let mut names = BTreeMap::new();
    names.insert("rclone_vfs".to_string(), "Rclone".to_string());
    names.insert("docker".to_string(), "Engine".to_string());
    names.insert("odd".to_string(), "a\x1b]0;t\x07b".to_string());
    let names = Some(&names);
    assert_eq!(display_name("rclone_vfs", names), "Rclone");
    assert_eq!(display_name("docker", names), "Engine");
    assert_eq!(display_name("docker", None), "Docker");
    assert_eq!(display_name("odd", names), "ab");
    for (unit, shown) in DEFAULT_NAMES {
        assert_eq!(display_name(unit, None), shown);
    }
    assert_eq!(
        display_name("saltbox_managed_docker_controller", None),
        "Saltbox Docker Controller"
    );
    assert_eq!(display_name("saltbox_managed_web", names), "web");
    assert_eq!(display_name("mergerfs", None), "mergerfs");
    assert_eq!(display_name("saltbox_managed_", None), "");
}

/// Each state's text as sb-go's `formatServiceLine` writes it.
#[test]
fn states_read_as_sb_gos() {
    let now = at(NOW);
    let plain = Paint::plain();
    let mut running = service("docker", "active", "running");
    assert_eq!(status(&running, now, &plain), "active/running");
    running.active_enter = Some(at("2026-11-10T09:30:00Z"));
    assert_eq!(status(&running, now, &plain), "active/running • 3d 2h");
    let exited = service("x", "active", "active");
    assert_eq!(status(&exited, now, &plain), "active");
    assert_eq!(status(&service("x", "active", ""), now, &plain), "active");
    assert_eq!(
        status(&service("x", "failed", "failed"), now, &plain),
        "failed"
    );
    assert_eq!(
        status(&service("x", "inactive", "dead"), now, &plain),
        "inactive"
    );
    assert_eq!(
        status(&service("x", "activating", "auto-restart"), now, &plain),
        "activating"
    );
    let mut job = service("x", "inactive", "dead");
    job.timer = Some(Timer {
        active: "active".to_string(),
        sub: "waiting".to_string(),
        next: Some(now + Duration::from_mins(130)),
    });
    assert_eq!(
        status(&job, now, &plain),
        "scheduled • timer active/waiting • next in 2h 10m"
    );
    job.timer = Some(Timer {
        active: "inactive".to_string(),
        sub: "dead".to_string(),
        next: None,
    });
    assert_eq!(status(&job, now, &plain), "inactive • timer inactive/dead");
    job.timer = Some(Timer {
        active: "active".to_string(),
        sub: "active".to_string(),
        next: Some(at("2026-11-13T11:00:00Z")),
    });
    assert_eq!(
        status(&job, now, &plain),
        "scheduled • timer active • next in soon"
    );
    // A failed timer's own state isn't the service's: still `inactive`.
    let mut failed = job.clone();
    failed.active = "failed".to_string();
    assert_eq!(status(&failed, now, &plain), "failed");
    // States from systemd are drawn safe.
    assert_eq!(
        status(&service("x", "re\x1b[2Jloading", ""), now, &plain),
        "reloading"
    );
}

/// The colours: success for active and a scheduled timer, error for
/// failed, warning for the rest.
#[test]
fn states_take_sb_gos_colours() {
    let now = at(NOW);
    let paint = painted();
    assert_eq!(
        status(&service("x", "active", "running"), now, &paint),
        paint.success("active/running")
    );
    assert_eq!(
        status(&service("x", "failed", "failed"), now, &paint),
        paint.error("failed")
    );
    assert_eq!(
        status(&service("x", "inactive", "dead"), now, &paint),
        paint.warning("inactive")
    );
    assert_eq!(
        status(&service("x", "deactivating", "stop"), now, &paint),
        paint.warning("deactivating")
    );
    let mut job = service("x", "inactive", "dead");
    job.timer = Some(Timer {
        active: "active".to_string(),
        sub: "waiting".to_string(),
        next: None,
    });
    assert_eq!(
        status(&job, now, &paint),
        paint.success("scheduled • timer active/waiting")
    );
    job.timer = Some(Timer {
        active: "inactive".to_string(),
        sub: String::new(),
        next: None,
    });
    assert_eq!(
        status(&job, now, &paint),
        paint.warning("inactive • timer inactive")
    );
}

/// Sorted by display name, padded to the longest by bytes, three
/// spaces before the status; nothing for no service.
#[test]
fn lines_are_sorted_by_display_name_and_padded() {
    let now = at(NOW);
    let found = [
        service("docker", "active", "running"),
        service("rclone_vfs", "failed", "failed"),
        service("saltbox_managed_web", "inactive", "dead"),
    ];
    let mut names = BTreeMap::new();
    names.insert("rclone_vfs".to_string(), "Rclone".to_string());
    assert_eq!(
        lines(&found, Some(&names), now, &Paint::plain()).text,
        "Docker   active/running\nRclone   failed\nweb      inactive"
    );
    assert_eq!(
        lines(&found, None, now, &Paint::plain()).text,
        "Docker       active/running\nrclone_vfs   failed\nweb          inactive"
    );
    assert_eq!(lines(&[], None, now, &Paint::plain()).text, "");
    // By bytes, as sb-go's `len`: `Plëx` is 5 bytes, 4 characters.
    names.insert("docker".to_string(), "Plëx".to_string());
    assert_eq!(
        lines(&found[..1], Some(&names), now, &Paint::plain()).text,
        "Plëx   active/running"
    );
    let mut two = found[..2].to_vec();
    two[1].name = "docker2".to_string();
    names.insert("docker2".to_string(), "Docker".to_string());
    assert_eq!(
        lines(&two, Some(&names), now, &Paint::plain()).text,
        "Docker   failed\nPlëx    active/running"
    );
    // The name isn't painted (sb-go's `DefaultStyle`), the status is.
    let paint = painted();
    assert_eq!(
        lines(&found[..1], None, now, &paint).text,
        format!("Docker   {}", paint.success("active/running"))
    );
}

/// A fake bus that lists `units` (unit, active, sub), with no unit
/// files, timers or times, and systemd on it.
fn on_bus(units: &[(&str, &str, &str)]) -> (FakeBus, Systemd) {
    let world = World {
        units: units
            .iter()
            .map(|(unit, active, sub)| Unit::new(&format!("{unit}.service"), active, sub))
            .collect(),
        ..World::default()
    };
    let bus = FakeBus::start(world);
    let systemd = Systemd::new().with_bus(bus.bus());
    (bus, systemd)
}

fn settings(enabled: bool, additional: &[&str], names: &[(&str, &str)]) -> config::Systemd {
    config::Systemd {
        enabled,
        additional_services: additional.iter().map(ToString::to_string).collect(),
        display_names: names
            .iter()
            .map(|(unit, shown)| ((*unit).to_string(), (*shown).to_string()))
            .collect(),
    }
}

/// motd.yml's additions join the default filters, its display names
/// apply; without motd.yml only the defaults show.
#[tokio::test]
async fn configured_names_join_the_defaults() {
    let (_bus, systemd) = on_bus(&[
        ("docker", "active", "running"),
        ("rclone_vfs", "failed", "failed"),
        ("ssh", "active", "running"),
        ("saltbox_managed_mergerfs", "inactive", "dead"),
    ]);
    let token = CancellationToken::new();
    let plain = Paint::plain();
    let configured = settings(
        true,
        &["rclone_vfs.service", ""],
        &[("rclone_vfs", "Rclone")],
    );
    assert_eq!(
        services(&systemd, Some(&configured), &plain, &token)
            .await
            .text,
        "Docker     active/running\nMergerfs   inactive\nRclone     failed"
    );
    assert_eq!(
        services(&systemd, None, &plain, &token).await.text,
        "Docker     active/running\nMergerfs   inactive"
    );
}

/// `enabled: false` hides the section without asking systemd; no
/// service matched hides it too.
#[tokio::test]
async fn disabled_or_nothing_matched_is_hidden() {
    let (bus, systemd) = on_bus(&[]);
    let token = CancellationToken::new();
    let off = settings(false, &[], &[]);
    assert_eq!(
        services(&systemd, Some(&off), &Paint::plain(), &token)
            .await
            .text,
        ""
    );
    assert_eq!(bus.calls(), Vec::<String>::new());
    let (_bus, systemd) = on_bus(&[("ssh", "active", "running")]);
    assert_eq!(
        services(&systemd, None, &Paint::plain(), &token).await.text,
        ""
    );
}

/// A list that can't be read is sb-go's error line, first line only,
/// in the error colour.
#[tokio::test]
async fn a_failing_list_is_an_error_line() {
    let mut world = World::default();
    world.failing.insert("ListUnitsByPatterns".into());
    let bus = FakeBus::start(world);
    let systemd = Systemd::new().with_bus(bus.bus());
    let token = CancellationToken::new();
    let text = services(&systemd, None, &Paint::plain(), &token).await.text;
    assert!(
        text.starts_with("Error: error getting services: failed to list systemd services: "),
        "{text}"
    );
    assert!(!text.contains('\n'), "{text}");
    let paint = painted();
    let text = services(&systemd, None, &paint, &token).await.text;
    assert!(text.starts_with(&paint.error("Error: ")[..10]), "{text:?}");
    assert!(text.ends_with("\x1b[0m"), "{text:?}");
}

/// The section's cap reaches the bus calls through the token:
/// cancelling it ends a hanging call at once, not at its 10 s.
#[tokio::test]
async fn cancelling_the_token_ends_a_hanging_list() {
    let mut world = World::default();
    world.hanging.insert("ListUnitsByPatterns".into());
    let bus = FakeBus::start(world);
    let systemd = Systemd::new().with_bus(bus.bus());
    let token = CancellationToken::new();
    let cancel = token.clone();
    let plain = Paint::plain();
    let start = std::time::Instant::now();
    let (text, ()) = tokio::join!(services(&systemd, None, &plain, &token), async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(
        text.text.starts_with("Error: error getting services: "),
        "{}",
        text.text
    );
    assert!(
        matches!(text.json, crate::Json::Error(_)),
        "{:?}",
        text.json
    );
}

/// Services' `--json` value (motd spec, `--json`): each unit in the
/// lines' order, with its name, the name shown, its state and status.
#[test]
fn the_value_lists_each_service() {
    let now = Timestamp::from_second(1_000_000).unwrap();
    let failed = Service {
        name: "saltbox_managed_docker".to_string(),
        active: "failed".to_string(),
        sub: "failed".to_string(),
        unit_file_state: None,
        active_enter: None,
        state_change: None,
        timer: None,
    };
    let out = lines(&[failed], None, now, &Paint::plain());
    assert_eq!(
        out.json,
        crate::Json::Value(json!({"services": [{
            "name": "saltbox_managed_docker",
            "display": "docker",
            "state": "failed",
            "status": "failed",
        }]}))
    );
    assert_eq!(
        lines(&[], None, now, &Paint::plain()).json,
        crate::Json::Empty
    );
}
