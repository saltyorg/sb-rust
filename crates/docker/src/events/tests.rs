use super::*;

use bollard::models::EventActor;
use serde_json::json;

use crate::connect::connect;
use crate::testing::{FakeEngine, Options, container_event};

/// The stream's next item, or a failure after 5 s rather than a hung
/// test run.
async fn next<S: Stream + Unpin>(events: &mut S) -> Option<S::Item> {
    tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
        .await
        .expect("the next item within 5 s")
}

#[test]
fn the_named_actions_map_and_others_pass_through() {
    let cases = [
        ("create", Action::Create),
        ("start", Action::Start),
        ("die", Action::Die),
        ("destroy", Action::Destroy),
        ("rename", Action::Rename),
        (
            "health_status: healthy",
            Action::HealthStatus("healthy".into()),
        ),
        (
            "health_status: unhealthy",
            Action::HealthStatus("unhealthy".into()),
        ),
        ("stop", Action::Other("stop".into())),
        (
            "exec_start: /bin/sh -c true",
            Action::Other("exec_start: /bin/sh -c true".into()),
        ),
        ("", Action::Other(String::new())),
    ];
    for (daemon, action) in cases {
        assert_eq!(Action::from_daemon(daemon), action, "{daemon:?}");
    }
}

#[test]
fn an_event_carries_the_id_and_the_name() {
    let message = EventMessage {
        action: Some("rename".into()),
        actor: Some(EventActor {
            id: Some("c0ffee".into()),
            attributes: Some(HashMap::from([
                ("name".into(), "new".into()),
                ("oldName".into(), "/old".into()),
            ])),
        }),
        ..EventMessage::default()
    };
    assert_eq!(
        ContainerEvent::from_message(message),
        ContainerEvent {
            action: Action::Rename,
            id: "c0ffee".into(),
            name: "new".into(),
        }
    );
}

#[test]
fn a_missing_actor_reads_as_empty() {
    let event = ContainerEvent::from_message(EventMessage::default());
    assert_eq!(
        event,
        ContainerEvent {
            action: Action::Other(String::new()),
            id: String::new(),
            name: String::new(),
        }
    );
    // A leading `/`, as other Docker names have, is dropped.
    let message = EventMessage {
        actor: Some(EventActor {
            id: None,
            attributes: Some(HashMap::from([("name".into(), "/app".into())])),
        }),
        ..EventMessage::default()
    };
    assert_eq!(ContainerEvent::from_message(message).name, "app");
}

#[tokio::test]
async fn container_events_come_until_the_daemon_ends_them() {
    let engine = FakeEngine::start(Options::default()).expect("fake Engine API");
    let daemon = connect(&engine.host()).await.expect("connect");
    engine.event(container_event("start", "c0ffee", "app"));
    // Not a container's: the type filter leaves it out.
    engine.event(json!({ "Type": "network", "Action": "connect", "Actor": { "ID": "n1" } }));
    // A health check's exec events, and an attach: no row changes, so
    // the daemon keeps them.
    for action in [
        "exec_create: true",
        "exec_start: true",
        "exec_die",
        "attach",
    ] {
        engine.event(container_event(action, "c0ffee", "app"));
    }
    engine.event(container_event("health_status: healthy", "c0ffee", "app"));
    let mut events = std::pin::pin!(container_events(&daemon));
    let first = next(&mut events).await.expect("an event").expect("read");
    assert_eq!(
        first,
        ContainerEvent {
            action: Action::Start,
            id: "c0ffee".into(),
            name: "app".into(),
        }
    );
    let second = next(&mut events).await.expect("an event").expect("read");
    assert_eq!(second.action, Action::HealthStatus("healthy".into()));
    // Sent as it comes.
    engine.event(container_event("die", "c0ffee", "app"));
    let third = next(&mut events).await.expect("an event").expect("read");
    assert_eq!(third.action, Action::Die);
    engine.end_events();
    assert!(next(&mut events).await.is_none());
    let path = engine.paths().pop().expect("a request");
    assert!(path.starts_with("/v1.57/events?"), "{path}");
    let query = path.split_once('?').map_or("", |(_, q)| q);
    let filters: HashMap<String, String> = form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let filters: HashMap<String, Vec<String>> =
        serde_json::from_str(&filters["filters"]).expect("a JSON object");
    assert_eq!(filters["type"], ["container"]);
    // Every action the viewer names, and the health states through
    // `health_status`'s prefix; no exec event.
    let asked = &filters["event"];
    for named in [
        "create",
        "start",
        "die",
        "destroy",
        "rename",
        "health_status",
    ] {
        assert!(asked.iter().any(|a| a == named), "{named}: {asked:?}");
    }
    assert!(!asked.iter().any(|a| a.starts_with("exec")), "{asked:?}");
    assert_eq!(filters.len(), 2, "{filters:?}");
}

/// One container's starts and dies, for its viewer: the daemon keeps
/// every other action and every other container's, but for names it
/// takes the name as a prefix of.
#[tokio::test]
async fn a_viewer_gets_its_containers_starts_and_dies() {
    let engine = FakeEngine::start(Options::default()).expect("fake Engine API");
    let daemon = connect(&engine.host()).await.expect("connect");
    engine.event(container_event("start", "beef", "other"));
    engine.event(container_event("health_status: healthy", "c0ffee", "app"));
    engine.event(container_event("exec_start: true", "c0ffee", "app"));
    engine.event(container_event("stop", "c0ffee", "app"));
    engine.event(container_event("start", "c0ffee", "app"));
    engine.event(container_event("die", "d00d", "app2"));
    engine.event(container_event("die", "c0ffee", "app"));
    engine.end_events();
    // Since the events' time: all of them held.
    let since = Timestamp::from_second(1_768_470_400).expect("a time");
    let events: Vec<ContainerEvent> = starts_and_dies(&daemon, "app", since)
        .map(|e| e.expect("read"))
        .collect()
        .await;
    let seen: Vec<(Action, &str)> = events
        .iter()
        .map(|e| (e.action.clone(), e.name.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (Action::Start, "app"),
            (Action::Die, "app2"),
            (Action::Die, "app")
        ]
    );
    let path = engine.paths().pop().expect("a request");
    let query = path.split_once('?').map_or("", |(_, q)| q);
    let filters: HashMap<String, String> = form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let filters: HashMap<String, Vec<String>> =
        serde_json::from_str(&filters["filters"]).expect("a JSON object");
    assert_eq!(filters["type"], ["container"]);
    assert_eq!(filters["container"], ["app"]);
    assert_eq!(filters["event"], ["start", "die"]);
    assert!(query.contains("since=1768470400.000000000"), "{query}");
}

/// With `since`, the events the daemon holds from that time come
/// first, those before it don't; without it, none it held (dockerd's
/// way, which the fake takes when asked).
#[tokio::test]
async fn since_sends_the_held_events_from_its_time() {
    use crate::testing::{Replay, container_event_at};
    let engine = FakeEngine::start(Options {
        replay: Replay::Since,
        ..Options::default()
    })
    .expect("fake Engine API");
    let daemon = connect(&engine.host()).await.expect("connect");
    let at = |nanos: i128| Timestamp::from_nanosecond(nanos).expect("a time");
    // A fraction of a second, to read as nanoseconds.
    let t = 1_768_470_400_000_000_500_i128;
    engine.event(container_event_at("start", "c0ffee", "app", at(t - 1)));
    engine.event(container_event_at("die", "c0ffee", "app", at(t)));
    engine.event(container_event_at("start", "c0ffee", "app", at(t + 1)));
    engine.end_events();
    let actions = |events: Vec<anyhow::Result<ContainerEvent>>| {
        events
            .into_iter()
            .map(|e| e.expect("read").action)
            .collect::<Vec<_>>()
    };
    let held = actions(starts_and_dies(&daemon, "app", at(t)).collect().await);
    assert_eq!(held, [Action::Die, Action::Start]);
    let none = actions(container_events(&daemon).collect().await);
    assert_eq!(none, []);
}

#[tokio::test]
async fn a_daemon_error_ends_the_events_with_its_message() {
    let engine = FakeEngine::start(Options {
        refuse_unversioned: true,
        ..Options::default()
    })
    .expect("fake Engine API");
    // A client left unversioned on purpose (`connect` versions every
    // request), so the daemon refuses its `/events`.
    let daemon = Daemon {
        docker: bollard::Docker::connect_with_host(&engine.host()).expect("client"),
        address: engine.host(),
        version: None,
        api_version: None,
        request_version: *bollard::API_DEFAULT_VERSION,
    };
    let mut events = std::pin::pin!(container_events(&daemon));
    let err = next(&mut events)
        .await
        .expect("an item")
        .expect_err("an error");
    let text = format!("{err:#}");
    assert!(
        text.contains("reading the container events")
            && text.contains("API without a version prefix is not supported"),
        "{text}"
    );
    assert!(next(&mut events).await.is_none());
}
