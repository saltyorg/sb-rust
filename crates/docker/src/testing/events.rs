//! The fake's `/events`, as dockerd serves it without `since`: one JSON
//! object a line, kept open, with the `type`, `event` and `container`
//! filters applied as dockerd applies them (`Filter::Include` in
//! <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/events/filter.go>,
//! `FuzzyMatch` in
//! <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/internal/filters/parse.go>)
//! (docs/platform-notes/docker-logs.md, "Container events"). A request
//! with `since` starts with the events given before it (with
//! [`FakeEngine::event`](super::FakeEngine::event)) whose `timeNano` is at
//! or after that time, as dockerd sends those it holds (`SubscribeTopic`
//! in <https://github.com/moby/moby/blob/docker-v29.0.0/daemon/events/events.go>).
//! Unlike dockerd, which sends only what happens after a request without
//! `since`, such a stream starts with every event given before it, so a
//! test needn't wait for the request before giving one, unless
//! [`Replay::Since`] asks for dockerd's way. A stream ends
//! once it has sent them all after
//! [`FakeEngine::end_events`](super::FakeEngine::end_events).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Fake, Replay, Shared, lock, record, refused};

/// A container event as dockerd writes it, for
/// [`FakeEngine::event`](super::FakeEngine::event), at a fixed time.
#[must_use]
pub fn container_event(action: &str, id: &str, name: &str) -> Value {
    const AT: jiff::Timestamp = jiff::Timestamp::constant(1_768_470_400, 0);
    container_event_at(action, id, name, AT)
}

/// [`container_event`] at `time`.
#[must_use]
pub fn container_event_at(action: &str, id: &str, name: &str, time: jiff::Timestamp) -> Value {
    json!({
        "Type": "container",
        "Action": action,
        "Actor": { "ID": id, "Attributes": { "name": name } },
        "scope": "local",
        "time": time.as_second(),
        "timeNano": time.as_nanosecond(),
    })
}

/// The request's `since` in nanoseconds, given as dockerd takes it from
/// bollard: Unix seconds, and a fraction of nanoseconds.
fn since(uri: &Uri) -> Option<i128> {
    let query: HashMap<String, String> = uri
        .query()
        .map_or_default(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect());
    let (secs, nanos) = query.get("since")?.split_once('.')?;
    Some(secs.parse::<i128>().ok()? * 1_000_000_000 + nanos.parse::<i128>().ok()?)
}

/// The request's `filters` (a JSON object of lists, as bollard sends
/// it); empty without one.
fn filters(uri: &Uri) -> HashMap<String, Vec<String>> {
    // Parsed as the controller fake does
    // (<https://docs.rs/form_urlencoded/1.2.2/form_urlencoded/fn.parse.html>);
    // why not axum's `Query`: the workspace builds axum without its `query`
    // feature.
    let query: HashMap<String, String> = uri
        .query()
        .map_or_default(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect());
    query
        .get("filters")
        .and_then(|f| serde_json::from_str(f).ok())
        .unwrap_or_default()
}

/// Whether `event` passes `filters`, as dockerd's `Filter::Include`
/// decides for these three: `type` exactly; `event` exactly, or as a
/// prefix once `health_status`, `exec_create` or `exec_start` is among
/// the values (`matchEvent`); `container` as a prefix of the ID or the
/// name (`fuzzyMatchName`). A filter not given passes everything.
fn kept(filters: &HashMap<String, Vec<String>>, event: &Value) -> bool {
    let exact = |key: &str, value: &str| {
        filters
            .get(key)
            .is_none_or(|values| values.iter().any(|v| v == value))
    };
    let prefix = |key: &str, value: &str| {
        filters
            .get(key)
            .is_none_or(|values| values.iter().any(|v| value.starts_with(v.as_str())))
    };
    let action = event["Action"].as_str().unwrap_or_default();
    let fuzzy = filters.get("event").is_some_and(|values| {
        values
            .iter()
            .any(|v| matches!(v.as_str(), "health_status" | "exec_create" | "exec_start"))
    });
    let actor = &event["Actor"];
    let id = actor["ID"].as_str().unwrap_or_default();
    let name = actor["Attributes"]["name"].as_str().unwrap_or_default();
    exact("type", event["Type"].as_str().unwrap_or_default())
        && if fuzzy {
            prefix("event", action)
        } else {
            exact("event", action)
        }
        && (prefix("container", id) || prefix("container", name))
}

/// Each kept event, one a line.
fn encode(filters: &HashMap<String, Vec<String>>, events: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    for event in events.iter().filter(|e| kept(filters, e)) {
        out.extend_from_slice(event.to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

/// An `/events` stream counted open ([`super::FakeEngine::open_events`])
/// while this lives: from its first wait for events until the server
/// drops the stream's state, when the stream ends or once the server sees
/// its client gone.
struct Open(Arc<Shared>);

impl Open {
    fn new(shared: Arc<Shared>) -> Self {
        shared.open_events.fetch_add(1, Ordering::SeqCst);
        Self(shared)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open_events.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) async fn events(State(shared): Fake, uri: Uri) -> Response {
    events_answer(shared, &uri, None)
}

pub(super) async fn events_at(State(shared): Fake, uri: Uri, Path(v): Path<String>) -> Response {
    events_answer(shared, &uri, Some(&v))
}

fn events_answer(shared: Arc<Shared>, uri: &Uri, version: Option<&str>) -> Response {
    record(&shared, uri);
    if let Some(refusal) = refused(&shared, version) {
        return refusal;
    }
    let headers = [
        // What Docker 29 sends (the platform note).
        ("Content-Type", "application/jsonl".to_string()),
        ("Api-Version", shared.max_version()),
    ];
    let filters = filters(uri);
    let changes = shared.changes.subscribe();
    // The events given before the request: those since its `since`, or
    // all of them or none without one.
    let (held, sent) = {
        let events = lock(&shared.events);
        let held: Vec<Value> = match since(uri) {
            Some(since) => events
                .iter()
                .filter(|e| {
                    e["timeNano"]
                        .as_i64()
                        .is_some_and(|t| i128::from(t) >= since)
                })
                .cloned()
                .collect(),
            None => match shared.options.replay {
                Replay::Since => Vec::new(),
                Replay::Given => events.clone(),
            },
        };
        (encode(&filters, &held), events.len())
    };
    let state = (shared, filters, sent, changes, held, None);
    // As the log follow: futures-util's `unfold` into axum's
    // `Body::from_stream` (<https://docs.rs/axum/0.8.9/axum/body/struct.Body.html#method.from_stream>).
    let body = futures_util::stream::unfold(state, |mut state| async move {
        let (shared, filters, sent, changes, held, open) = &mut state;
        if !held.is_empty() {
            let bytes = std::mem::take(held);
            return Some((Ok::<_, std::io::Error>(Bytes::from(bytes)), state));
        }
        loop {
            {
                let events = lock(&shared.events);
                if events.len() > *sent {
                    let bytes = encode(filters, &events[*sent..]);
                    *sent = events.len();
                    drop(events);
                    if bytes.is_empty() {
                        continue;
                    }
                    return Some((Ok::<_, std::io::Error>(Bytes::from(bytes)), state));
                }
                if shared.events_ended.load(Ordering::SeqCst) {
                    return None;
                }
            }
            // Waiting: open, until the state is dropped.
            if open.is_none() {
                *open = Some(Open::new(Arc::clone(shared)));
            }
            if changes.changed().await.is_err() {
                return None;
            }
        }
    });
    (StatusCode::OK, headers, Body::from_stream(body)).into_response()
}
