use std::time::Instant;

use super::*;
use crate::bus::testing::{FakeBus, Session as Fake, World};

fn sessions(list: Vec<Fake>) -> World {
    World {
        sessions: list,
        ..World::default()
    }
}

#[tokio::test]
async fn each_session_comes_with_its_class_and_state() {
    let bus = FakeBus::start(sessions(vec![
        Fake::new("c2", "manager", "active"),
        Fake::new("c3", "user", "closing"),
        Fake::new("4", "user", "active"),
    ]));
    let found = Logind::new()
        .with_bus(bus.bus())
        .sessions()
        .await
        .expect("sessions");
    let found: Vec<(&str, Option<&str>, Option<&str>)> = found
        .iter()
        .map(|s| (s.id.as_str(), s.class.as_deref(), s.state.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("c2", Some("manager"), Some("active")),
            ("c3", Some("user"), Some("closing")),
            ("4", Some("user"), Some("active")),
        ]
    );
}

/// A property that can't be read is `None`, the others kept.
#[tokio::test]
async fn an_unread_property_is_none() {
    let mut gone = Fake::new("c5", "user", "active");
    gone.state = None;
    let mut world = sessions(vec![gone, Fake::new("c6", "user", "online")]);
    world.failing.insert("Class".into());
    let bus = FakeBus::start(world);
    let found = Logind::new()
        .with_bus(bus.bus())
        .sessions()
        .await
        .expect("sessions");
    assert_eq!(
        found,
        [
            Session {
                id: "c5".into(),
                class: None,
                state: None
            },
            Session {
                id: "c6".into(),
                class: None,
                state: Some("online".into())
            },
        ]
    );
}

#[tokio::test]
async fn no_session_is_an_empty_list() {
    let bus = FakeBus::start(World::default());
    let found = Logind::new()
        .with_bus(bus.bus())
        .sessions()
        .await
        .expect("sessions");
    assert_eq!(found, []);
    assert_eq!(bus.calls(), ["ListSessions"]);
}

#[tokio::test]
async fn a_failed_list_or_no_bus_is_the_error() {
    let mut world = World::default();
    world.failing.insert("ListSessions".into());
    let bus = FakeBus::start(world);
    let error = Logind::new()
        .with_bus(bus.bus())
        .sessions()
        .await
        .expect_err("failed");
    assert!(
        error
            .to_string()
            .starts_with("logind's sessions not listed: ListSessions: "),
        "{error}"
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let address = format!("unix:path={}", dir.path().join("none").display());
    let error = Logind::new()
        .with_bus(Bus::at(address))
        .sessions()
        .await
        .expect_err("no bus");
    assert!(
        error
            .to_string()
            .starts_with("logind's sessions not listed: connect to the system bus: "),
        "{error}"
    );
}

/// A session's hung property holds the whole call to its limit.
#[tokio::test]
async fn a_hung_call_is_the_error_at_the_limit() {
    let mut world = sessions(vec![Fake::new("c2", "user", "active")]);
    world.hanging.insert("State".into());
    let bus = FakeBus::start(world);
    let limit = Duration::from_millis(500);
    let start = Instant::now();
    let error = Logind::new()
        .with_bus(bus.bus())
        .with_timeout(limit)
        .sessions()
        .await
        .expect_err("hung");
    assert!(start.elapsed() >= limit);
    assert!(
        error.to_string().ends_with("didn't answer within 500ms"),
        "{error}"
    );
}

#[test]
fn the_limit_is_sb_gos_five_seconds() {
    // A change detector of a spec number (motd spec, Difference 7).
    assert_eq!(Logind::default().timeout, Duration::from_secs(5));
}
