//! The container list read into only the fields a row uses (docker spec,
//! "Rows"; performance round 5, motd finding 3): `sb docker ps`, motd's
//! Docker and Traefik lines and the log picker list through it alike.
//!
//! Why not bollard's model: `Docker::list_containers` reads every field
//! of every entry into a `ContainerSummary`, each of a Saltbox
//! container's labels (44 on a typical app), its mounts and its networks
//! into strings and hashed maps: about 0.16 M instructions for an entry
//! of 5 KB, 8.5% of a login at 60 containers and a third of `sb docker
//! ps` at 200. sb reads an entry's ID, names, state, health and ports,
//! and of its labels only the Traefik service ports. bollard has no
//! request that hands back the body (its `process_into_value` is
//! crate-private), so this one request goes beside it, on the client and
//! connector bollard itself uses for a Unix socket (bollard 0.22.0's
//! `Docker::connect_with_unix`: hyper-util's legacy `Client` on
//! hyperlocal's `UnixConnector`,
//! <https://docs.rs/hyperlocal/0.9.1/hyperlocal/struct.UnixConnector.html>),
//! at the daemon's request version, with bollard's request timeout (over
//! the body too, which is capped) and bollard's own error for each
//! failure (its `Docker::process_request` and `decode_response`). The entry is mapped into bollard's
//! `ContainerSummary`, so the rows are built as before. A daemon on
//! `tcp://` or `http://` is listed through bollard's model: Saltbox's
//! daemon is on its socket.

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use bollard::ClientVersion;
use bollard::errors::Error;
use bollard::models::{
    ContainerSummary, ContainerSummaryHealth, ContainerSummaryStateEnum, PortSummary,
};
use http_body_util::BodyExt as _;
use http_body_util::{LengthLimitError, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};

/// A list entry: the fields of bollard's `ContainerSummary` a row reads,
/// under the same names and types.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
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

/// The list's cap: an entry is about 5 KB (above), so some 13,000
/// containers, the 64 MiB motd's qBittorrent reads a whole list up to. A
/// cut list can't be read, so a longer one is refused, as sb-config's
/// `body_within` refuses one, not cut as its `body` and the control
/// client's `body` cut a text they show in part. Why not read it without
/// a cap, as bollard's list does: the answer is held in memory whole.
const MAX_LIST: usize = 64 << 20;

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

/// Every container (`all=true`, `size=false`: bollard's query), from the
/// daemon on the Unix socket at `socket`, asked at API `version`, its
/// whole answer awaited for at most `timeout` and read up to 64 MiB: as
/// bollard's
/// `list_containers` gives them, but for the
/// fields no row reads.
///
/// # Errors
///
/// bollard's error for each failure, as its own list call returns it: the
/// connection's or the request's, a timeout, the daemon's answer other
/// than a success (its status and message), or a body that isn't the list;
/// an I/O error for a body past the cap.
pub(crate) async fn entries(
    socket: &str,
    version: &ClientVersion,
    timeout: Duration,
) -> Result<Vec<ContainerSummary>, Error> {
    entries_within(socket, version, timeout, MAX_LIST).await
}

/// [`entries`], the body read up to `cap` bytes.
async fn entries_within(
    socket: &str,
    version: &ClientVersion,
    timeout: Duration,
    cap: usize,
) -> Result<Vec<ContainerSummary>, Error> {
    let mut builder = Client::builder(TokioExecutor::new());
    builder.pool_max_idle_per_host(0);
    let client = builder.build(hyperlocal::UnixConnector);
    let uri = hyperlocal::Uri::new(
        socket,
        &format!("/v{version}/containers/json?all=true&size=false"),
    );
    let request =
        http::Request::get(http::Uri::from(uri)).body(bollard::body_full(Vec::new().into()))?;
    // The head and the whole body under one timeout, the body cut off
    // past `cap` by http-body-util's `Limited`
    // (<https://docs.rs/http-body-util/0.1.5/http_body_util/struct.Limited.html>):
    // a daemon that stalls after its head, or sends without end, ends the
    // read as a late head does.
    // A body error other than the cap's is hyper's, which bollard turns
    // into its own `HyperResponseError`, as its list call would.
    let answer = async {
        let response = client.request(request).await?;
        let status = response.status();
        let body = Limited::new(response.into_body(), cap)
            .collect()
            .await
            .map_err(|err| {
                if err.is::<LengthLimitError>() {
                    let what = if status.is_success() {
                        "the container list"
                    } else {
                        "the daemon's error answer"
                    };
                    Error::from(io::Error::other(format!(
                        "{what} is larger than {}",
                        limit(cap)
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
    let (status, body) = match tokio::time::timeout(timeout, answer).await {
        Ok(answer) => answer?,
        Err(_) => return Err(Error::RequestTimeoutError),
    };
    if !(status.is_success()
        || status == http::StatusCode::NOT_MODIFIED
        || status == http::StatusCode::SWITCHING_PROTOCOLS)
    {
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
        return Err(Error::DockerResponseServerError {
            status_code: status.as_u16(),
            message,
        });
    }
    let entries: Vec<Entry> = serde_json::from_slice(&body).map_err(|err| {
        if err.is_data() || err.is_syntax() {
            Error::JsonDataError {
                message: err.to_string(),
                column: err.column(),
            }
        } else {
            err.into()
        }
    })?;
    Ok(entries.into_iter().map(ContainerSummary::from).collect())
}

#[cfg(test)]
mod tests;
