//! The daemon's container events, for the log picker and viewer (docker
//! spec, `events.rs`; tui spec, "Live updates" and the docker follow):
//! an event marks the picker's container list stale, and a `start` lets a
//! stopped follow resume. Read through bollard's `Docker::events`
//! (<https://docs.rs/bollard/0.22.0/bollard/struct.Docker.html#method.events>)
//! with the `type=container` filter its example shows, and the actions
//! (`event`) and container (`container`) each reader needs, so the
//! daemon keeps the rest, a health check's three exec events every few
//! seconds above all (perf round 5, item 6); the shapes are in
//! docs/platform-notes/docker-logs.md, "Container events".

use std::collections::HashMap;

use bollard::models::EventMessage;
use bollard::query_parameters::EventsOptionsBuilder;
use futures_util::stream::BoxStream;
use futures_util::{Stream, StreamExt as _};
use jiff::Timestamp;

use crate::connect::Daemon;

/// What happened to a container. The ones the viewer acts on are named;
/// the rest come through as the daemon wrote them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Create,
    Start,
    Die,
    Destroy,
    Rename,
    /// `health_status: <state>`, with the state (`healthy`, `unhealthy`,
    /// `starting`).
    HealthStatus(String),
    /// Any other action (`stop`, `kill`, `exec_start: <command>`, ...).
    Other(String),
}

impl Action {
    fn from_daemon(action: &str) -> Self {
        match action {
            "create" => Action::Create,
            "start" => Action::Start,
            "die" => Action::Die,
            "destroy" => Action::Destroy,
            "rename" => Action::Rename,
            other => match other.strip_prefix("health_status: ") {
                Some(state) => Action::HealthStatus(state.to_string()),
                None => Action::Other(other.to_string()),
            },
        }
    }
}

/// One container event: what happened, to which container. `name` is
/// the container's name without Docker's leading `/` (after a rename, the
/// new one); either is empty when the daemon left it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerEvent {
    pub action: Action,
    pub id: String,
    pub name: String,
}

impl ContainerEvent {
    fn from_message(message: EventMessage) -> Self {
        let (id, mut attributes) = message
            .actor
            .map_or_default(|actor| (actor.id, actor.attributes));
        let name = attributes
            .as_mut()
            .and_then(|attributes| attributes.remove("name"))
            .unwrap_or_default();
        ContainerEvent {
            action: Action::from_daemon(message.action.as_deref().unwrap_or_default()),
            id: id.unwrap_or_default(),
            name: name.strip_prefix('/').unwrap_or(&name).to_string(),
        }
    }
}

/// The actions that can change a picker row: its state, status, health,
/// restart count, times or name. Not a health check's `exec_create`,
/// `exec_start` and `exec_die` (its result comes as `health_status`), nor
/// `attach`, `commit`, `copy`, `detach`, `export`, `resize` or `top`.
/// With `health_status` among them, dockerd matches each as a prefix of
/// the event's action (`matchEvent` in
/// <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/events/filter.go>, and `FuzzyMatch` in
/// <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/internal/filters/parse.go>), so
/// `health_status` takes `health_status: healthy` and its other states.
const ROW_ACTIONS: [&str; 13] = [
    "create",
    "start",
    "die",
    "destroy",
    "rename",
    "health_status",
    "stop",
    "kill",
    "pause",
    "unpause",
    "restart",
    "oom",
    "update",
];

/// The daemon's container messages, as bollard reads them with the
/// `type=container` filter and `filters`, boxed (`StreamExt::boxed`,
/// <https://docs.rs/futures-util/0.3.34/futures_util/stream/trait.StreamExt.html#method.boxed>),
/// so sb-docker alone compiles bollard's and hyper's client under it, not
/// sb-tui, which polls the events (ADR-026's amendment). Not inlined, so
/// no caller's crate gets the wrapper, and with it the stream's code,
/// back.
///
/// With `since`, the daemon first sends the events it still holds from
/// that time on (`EventsOptionsBuilder::since`,
/// <https://docs.rs/bollard-stubs/1.57.0-rc.29.10.0/bollard_stubs/query_parameters/struct.EventsOptionsBuilder.html#method.since>),
/// then the new ones: dockerd takes those it holds and subscribes the
/// stream under one lock (`SubscribeTopic` in
/// <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/events/events.go>),
/// so none falls between. It holds the last 256 events only
/// (`eventsLimit` there), and none from before it started. An event
/// stored just before the subscription can come twice, held and live
/// (`PublishMessage` publishes after unlocking): a reader takes that.
#[inline(never)]
fn messages<'a>(
    daemon: &Daemon,
    filters: impl IntoIterator<Item = (&'a str, Vec<&'a str>)>,
    since: Option<Timestamp>,
) -> BoxStream<'static, Result<EventMessage, bollard::errors::Error>> {
    let mut all = HashMap::from([("type", vec!["container"])]);
    all.extend(filters);
    let mut options = EventsOptionsBuilder::default().filters(&all);
    if let Some(since) = since {
        options = options.since(&api_time(since));
    }
    daemon.docker.events(Some(options.build())).boxed()
}

/// A time as the events API takes it: Unix seconds and nanoseconds,
/// `1768470400.000000123` (moby's `timetypes.GetTimestamp`, which
/// `ParseTimestamps` reads as seconds and nanoseconds,
/// <https://github.com/moby/moby/blob/docker-v29.0.0/api/types/time/timestamp.go>).
fn api_time(time: Timestamp) -> String {
    format!("{}.{:09}", time.as_second(), time.subsec_nanosecond())
}

/// The daemon's container events from now on that can change a picker
/// row ([`ROW_ACTIONS`]). The stream ends when the daemon ends it, or
/// after its first error, which is its last item and carries the
/// daemon's message.
pub fn container_events(
    daemon: &Daemon,
) -> impl Stream<Item = anyhow::Result<ContainerEvent>> + Send + 'static {
    events(messages(daemon, [("event", ROW_ACTIONS.to_vec())], None))
}

/// The `start` and `die` events from `since` on of the container named
/// `name`, for its log viewer, as [`container_events`] ends: those the
/// daemon still holds ([`messages`]), then the new ones, so a start
/// between `since` and the stream's subscription isn't missed. dockerd
/// matches `name` as a prefix of a container's name or of its ID
/// (`fuzzyMatchName` in
/// <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/events/filter.go>), so a reader
/// still compares the name.
pub fn starts_and_dies(
    daemon: &Daemon,
    name: &str,
    since: Timestamp,
) -> impl Stream<Item = anyhow::Result<ContainerEvent>> + Send + 'static {
    events(messages(
        daemon,
        [("container", vec![name]), ("event", vec!["start", "die"])],
        Some(since),
    ))
}

/// The messages as events, `None` after an error.
fn events(
    events: BoxStream<'static, Result<EventMessage, bollard::errors::Error>>,
) -> impl Stream<Item = anyhow::Result<ContainerEvent>> + Send + 'static {
    // futures-util's documented way to turn a state machine into a stream
    // (<https://docs.rs/futures-util/0.3.34/futures_util/stream/fn.unfold.html>):
    // `None` once an error has been sent. Why not a plain `map`: bollard's
    // stream does end after an error today (a refused request is a
    // one-shot future; tokio-util's `FramedRead` ends after a decode or
    // read error), but bollard's docs don't promise it, and `FramedRead`
    // may read again if polled past that end.
    futures_util::stream::unfold(Some(events), |events| async move {
        let mut events = events?;
        match events.next().await? {
            Ok(message) => Some((Ok(ContainerEvent::from_message(message)), Some(events))),
            Err(err) => Some((
                Err(anyhow::Error::new(err).context("reading the container events")),
                None,
            )),
        }
    })
}

#[cfg(test)]
mod tests;
