//! The container list and the inspects read into only the fields a row
//! uses (docker spec, "Rows", decisions 14 and 19): `sb docker ps`, motd's
//! Docker and Traefik lines and the log picker all list through it.
//!
//! Why not bollard's model: `Docker::list_containers` reads every field
//! of every entry into a `ContainerSummary`, each of a Saltbox
//! container's labels (44 on a typical app), its mounts and its networks
//! into strings and hashed maps: about 0.16 M instructions for an entry
//! of 5 KB, 8.5% of a login at 60 containers and a third of `sb docker
//! ps` at 200. sb reads an entry's ID, names, state, health and ports,
//! and of its labels only the Traefik service ports. An inspect is twice
//! the size, with the environment and the host config besides. bollard has
//! no request that hands back a list's or an inspect's body (its
//! `process_into_value` is crate-private), so these requests go beside it,
//! on the client and connector bollard itself uses for a Unix socket
//! (bollard 0.22.0's `Docker::connect_with_unix`: hyper-util's legacy
//! `Client` on hyperlocal's `UnixConnector`,
//! <https://docs.rs/hyperlocal/0.9.1/hyperlocal/struct.UnixConnector.html>),
//! with connections kept for one listing, where bollard's opens one for
//! each inspect (`pool_max_idle_per_host(0)`),
//! at the daemon's request version, with bollard's request timeout (over
//! the body too, which is capped) and bollard's own error for each
//! failure (its `Docker::process_request` and `decode_response`). The
//! answers are mapped into bollard's `ContainerSummary` and
//! `ContainerInspectResponse`, so the rows are built as before. A daemon
//! on `tcp://` or `http://` is read through bollard's model: Saltbox's
//! daemon is on its socket.
//!
//! Why not bollard's `connect_with_custom_transport`: a client of ours
//! there could keep connections, but every answer is still read into the
//! whole model. Why not reqwest's `unix_socket`: its errors read
//! otherwise than bollard's, and the cap would be ours all the same.

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use bollard::ClientVersion;
use bollard::errors::Error;
use bollard::models::{
    ContainerConfig, ContainerInspectResponse, ContainerState, ContainerStateStatusEnum,
    ContainerSummary, ContainerSummaryHealth, ContainerSummaryStateEnum, Health, HealthStatusEnum,
    NetworkSettings, PortMap, PortSummary,
};
use futures_util::stream::BoxStream;
use http_body_util::BodyExt as _;
use http_body_util::{Full, LengthLimitError, Limited, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use hyperlocal::UnixConnector;
use serde::Deserialize;
use serde::de::{DeserializeOwned, DeserializeSeed, IgnoredAny, MapAccess, Visitor};

/// A list entry: the fields of bollard's `ContainerSummary` a
/// [`Row`](crate::ps::Row) reads, under the same names and types. The
/// structs here are `expecting` bollard's, whose names serde's errors give
/// (<https://serde.rs/container-attrs.html#expecting>).
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct ContainerSummary")]
pub(crate) struct Entry {
    id: Option<String>,
    names: Option<Vec<String>>,
    state: Option<ContainerSummaryStateEnum>,
    health: Option<ContainerSummaryHealth>,
    #[serde(default, deserialize_with = "service_labels")]
    labels: Option<HashMap<String, String>>,
    ports: Option<Vec<PortSummary>>,
}

impl From<Entry> for ContainerSummary {
    fn from(entry: Entry) -> Self {
        ContainerSummary {
            id: entry.id,
            names: entry.names,
            state: entry.state,
            health: entry.health,
            labels: entry.labels,
            ports: entry.ports,
            ..ContainerSummary::default()
        }
    }
}

/// A list entry for a [`Standing`](crate::ps::Standing), which has no
/// place for ports: [`Entry`] without its labels and ports.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct ContainerSummary")]
pub(crate) struct StandingEntry {
    id: Option<String>,
    names: Option<Vec<String>>,
    state: Option<ContainerSummaryStateEnum>,
    health: Option<ContainerSummaryHealth>,
}

impl From<StandingEntry> for ContainerSummary {
    fn from(entry: StandingEntry) -> Self {
        ContainerSummary {
            id: entry.id,
            names: entry.names,
            state: entry.state,
            health: entry.health,
            ..ContainerSummary::default()
        }
    }
}

/// An inspect's answer: the fields of bollard's `ContainerInspectResponse`
/// a row reads, under the same names and types, as are the parts below.
#[derive(Deserialize)]
#[serde(
    rename_all = "PascalCase",
    expecting = "struct ContainerInspectResponse"
)]
struct Inspect {
    created: Option<String>,
    restart_count: Option<i64>,
    state: Option<InspectState>,
    config: Option<InspectConfig>,
    network_settings: Option<InspectNetwork>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct ContainerState")]
struct InspectState {
    status: Option<ContainerStateStatusEnum>,
    #[serde(rename = "OOMKilled")]
    oom_killed: Option<bool>,
    exit_code: Option<i64>,
    error: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    health: Option<InspectHealth>,
}

/// The health word alone: the probes' log holds their output.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct Health")]
struct InspectHealth {
    status: Option<HealthStatusEnum>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct ContainerConfig")]
struct InspectConfig {
    #[serde(default, deserialize_with = "service_labels")]
    labels: Option<HashMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", expecting = "struct NetworkSettings")]
struct InspectNetwork {
    ports: Option<PortMap>,
}

impl From<Inspect> for ContainerInspectResponse {
    fn from(inspect: Inspect) -> Self {
        ContainerInspectResponse {
            created: inspect.created,
            restart_count: inspect.restart_count,
            state: inspect.state.map(|state| ContainerState {
                status: state.status,
                oom_killed: state.oom_killed,
                exit_code: state.exit_code,
                error: state.error,
                started_at: state.started_at,
                finished_at: state.finished_at,
                health: state.health.map(|health| Health {
                    status: health.status,
                    ..Health::default()
                }),
                ..ContainerState::default()
            }),
            config: inspect.config.map(|config| ContainerConfig {
                labels: config.labels,
                ..ContainerConfig::default()
            }),
            network_settings: inspect.network_settings.map(|network| NetworkSettings {
                ports: network.ports,
                ..NetworkSettings::default()
            }),
            ..ContainerInspectResponse::default()
        }
    }
}

/// Whether a label's key can name a Traefik service's port: the first of
/// `ps::traefik_ports`'s conditions (it calls this), which reads no other
/// label.
pub(crate) fn service_port(key: &str) -> bool {
    key.contains("traefik.http.services")
}

/// A label's key, kept when [`service_port`] may read it.
struct Key;

impl<'de> DeserializeSeed<'de> for Key {
    type Value = Option<String>;

    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_str(self)
    }
}

impl Visitor<'_> for Key {
    type Value = Option<String>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a label's name")
    }

    fn visit_str<E: serde::de::Error>(self, key: &str) -> Result<Self::Value, E> {
        Ok(service_port(key).then(|| key.to_string()))
    }
}

/// `Labels`: a mapping, of which only the Traefik service ports are
/// kept, or null.
struct Labels;

impl<'de> Visitor<'de> for Labels {
    type Value = Option<HashMap<String, String>>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // serde's own for a `HashMap`, as bollard's model words it.
        f.write_str("a map")
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut kept = HashMap::new();
        while let Some(key) = map.next_key_seed(Key)? {
            match key {
                Some(key) => {
                    kept.insert(key, map.next_value::<String>()?);
                }
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Some(kept))
    }
}

fn service_labels<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<HashMap<String, String>>, D::Error> {
    de.deserialize_any(Labels)
}

/// An answer's cap: a list entry is about 5 KB (above), so some 13,000
/// containers, the 64 MiB motd's qBittorrent reads a whole list up to. An
/// inspect, about 10 KB, has the same. A cut answer can't be read, so a
/// longer one is refused, as sb-config's `body_within` refuses one, not
/// cut as its `body` and the control client's `body` cut a text they show
/// in part. Why not read it without a cap, as bollard does: the answer is
/// held in memory whole.
const MAX_ANSWER: usize = 64 << 20;

/// `cap` in words: whole MiB as MiB, anything else in bytes. Why not
/// indicatif's `BinaryBytes`: it prints "1.00 MiB" and "1000 B", which
/// would change the text sb shows today.
fn limit(cap: usize) -> String {
    if cap >= 1 << 20 && cap.is_multiple_of(1 << 20) {
        format!("{} MiB", cap >> 20)
    } else {
        format!("{cap} bytes")
    }
}

/// A daemon's error body (bollard's `DockerServerErrorMessage`).
#[derive(Deserialize)]
struct Message {
    message: String,
}

/// Whether `id` goes into a request path as it is: ASCII letters and
/// digits, no more than a container ID's 64 (Docker's are 64 hex digits).
/// The daemon gives the IDs, but the path is built here, where bollard
/// escapes a segment and refuses dots (its `escape_segment` and
/// `check_dot_segments`, crate-private) and hyperlocal panics on a path
/// that isn't one. Any other ID is left to bollard's own inspect.
pub(crate) fn plain_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// bollard's request body, which it doesn't export (0.22.0's `BodyType`,
/// src/docker.rs): the same type, so hyper's client is compiled once.
type RequestBody =
    http_body_util::Either<Full<Bytes>, StreamBody<BoxStream<'static, io::Result<Frame<Bytes>>>>>;

/// One listing's requests to the daemon on a Unix socket, at one API
/// version. The connections an answer was read from whole are kept for the
/// next request and closed as the listing drops this
/// (<https://docs.rs/hyper-util/0.1.22/hyper_util/client/legacy/struct.Builder.html#method.pool_max_idle_per_host>):
/// kept any longer, one could be used after the daemon closed it. Within a
/// listing dockerd closes none while it runs: its server sets no idle
/// timeout (moby 28.5.2 and 29.1.0, `daemon.go`'s `http.Server`).
pub(crate) struct Requests<'a> {
    client: Client<UnixConnector, RequestBody>,
    socket: &'a str,
    version: ClientVersion,
    timeout: Duration,
    cap: usize,
}

impl<'a> Requests<'a> {
    /// Requests to the daemon on the Unix socket at `socket`, asked at API
    /// `version`, each answer awaited whole for at most `timeout` and read
    /// up to 64 MiB, on at most `connections` kept.
    pub(crate) fn new(
        socket: &'a str,
        version: ClientVersion,
        timeout: Duration,
        connections: usize,
    ) -> Self {
        let mut builder = Client::builder(TokioExecutor::new());
        builder.pool_max_idle_per_host(connections);
        Self {
            client: builder.build(UnixConnector),
            socket,
            version,
            timeout,
            cap: MAX_ANSWER,
        }
    }

    /// Every container (`all=true`, `size=false`: bollard's query), each
    /// entry read into an `E`: as bollard's `list_containers` gives them,
    /// but for the fields an `E` leaves out.
    ///
    /// # Errors
    ///
    /// bollard's error for each failure, as its own list call returns it:
    /// the connection's or the request's, a timeout, the daemon's answer
    /// other than a success (its status and message), or a body that isn't
    /// the list; an I/O error for a body past the cap.
    pub(crate) async fn list<E>(&self) -> Result<Vec<ContainerSummary>, Error>
    where
        E: DeserializeOwned + Into<ContainerSummary>,
    {
        let body = self
            .get("/containers/json?all=true&size=false", "the container list")
            .await?;
        let entries: Vec<E> = parsed(&body)?;
        Ok(entries.into_iter().map(E::into).collect())
    }

    /// The inspect of the container `id`, a [`plain_id`]: as bollard's
    /// `inspect_container` gives it, but for the fields no row reads.
    ///
    /// # Errors
    ///
    /// As [`Requests::list`], each as bollard's inspect returns it.
    pub(crate) async fn inspect(&self, id: &str) -> Result<ContainerInspectResponse, Error> {
        let body = self
            .get(&format!("/containers/{id}/json"), "the container's inspect")
            .await?;
        parsed::<Inspect>(&body).map(Inspect::into)
    }

    /// The body of a successful `GET` of `path`, which an answer past the
    /// cap names as `what`.
    async fn get(&self, path: &str, what: &str) -> Result<Bytes, Error> {
        let uri = hyperlocal::Uri::new(self.socket, &format!("/v{}{path}", self.version));
        let request =
            http::Request::get(http::Uri::from(uri)).body(bollard::body_full(Bytes::new()))?;
        // The head and the whole body under one timeout, the body cut off
        // past `cap` by http-body-util's `Limited`
        // (<https://docs.rs/http-body-util/0.1.5/http_body_util/struct.Limited.html>):
        // a daemon that stalls after its head, or sends without end, ends the
        // read as a late head does.
        // A body error other than the cap's is hyper's, which bollard turns
        // into its own `HyperResponseError`, as its own calls would.
        let answer = async {
            let response = self.client.request(request).await?;
            let status = response.status();
            let body = Limited::new(response.into_body(), self.cap)
                .collect()
                .await
                .map_err(|err| {
                    if err.is::<LengthLimitError>() {
                        let what = if status.is_success() {
                            what
                        } else {
                            "the daemon's error answer"
                        };
                        Error::from(io::Error::other(format!(
                            "{what} is larger than {}",
                            limit(self.cap)
                        )))
                    } else {
                        match err.downcast::<hyper::Error>() {
                            Ok(err) => Error::from(*err),
                            Err(err) => Error::from(io::Error::other(err)),
                        }
                    }
                })?
                .to_bytes();
            Ok::<_, Error>((status, body))
        };
        let (status, body) = match tokio::time::timeout(self.timeout, answer).await {
            Ok(answer) => answer?,
            Err(_) => return Err(Error::RequestTimeoutError),
        };
        if status.is_success()
            || status == http::StatusCode::NOT_MODIFIED
            || status == http::StatusCode::SWITCHING_PROTOCOLS
        {
            return Ok(body);
        }
        let contents = String::from_utf8_lossy(&body).into_owned();
        let message = if contents.is_empty() {
            contents
        } else {
            match serde_json::from_str::<Message>(&contents) {
                Ok(found) => found.message,
                Err(err) if err.is_data() || err.is_syntax() => contents,
                Err(err) => return Err(err.into()),
            }
        };
        Err(Error::DockerResponseServerError {
            status_code: status.as_u16(),
            message,
        })
    }
}

/// `body` read as a `T`, a failure as bollard's `decode_response` words it.
fn parsed<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|err| {
        if err.is_data() || err.is_syntax() {
            Error::JsonDataError {
                message: err.to_string(),
                column: err.column(),
            }
        } else {
            err.into()
        }
    })
}

#[cfg(test)]
mod tests;
