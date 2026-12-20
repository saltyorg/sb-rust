//! Talking to the daemon (docker spec, "Daemon", "API version", "Rows",
//! "Errors"): which address `DOCKER_HOST` names, the connection, the API
//! version its version call chooses for every request, and the list with
//! an inspect per container, or for `ps`'s rows only the containers whose
//! row the list doesn't give.

use anyhow::Context;
use bollard::errors::Error;
use bollard::models::{ContainerInspectResponse, ContainerSummary};
use bollard::query_parameters::{InspectContainerOptions, ListContainersOptionsBuilder};
use bollard::{API_DEFAULT_VERSION, ClientVersion, Docker};
use futures_util::stream::{self, StreamExt};

use crate::ps::{Row, Standing, short_id};
use crate::slim::{self, Requests};

/// A setting that is set: unset or empty count as unset, as in sb-go.
fn set(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

/// Docker's default socket: bollard's `DEFAULT_SOCKET` (bollard 0.22.0
/// `src/docker.rs`), which it doesn't export; sb-go's client uses the same.
const DEFAULT_SOCKET: &str = "unix:///var/run/docker.sock";

/// The address to connect to, from `DOCKER_HOST`, `DOCKER_TLS_VERIFY` and
/// `DOCKER_CERT_PATH` (unset or empty: not set, as sb-go).
///
/// bollard is built without TLS (docker spec, "Daemon"): with a TLS
/// setting it would connect `tcp://` in plain text where sb-go uses TLS,
/// so any TLS or ssh setting stops with an error naming it. Why not
/// `Docker::connect_with_defaults()`: it reads `DOCKER_HOST` itself and
/// fails on an empty one, which sb-go treats as unset.
///
/// # Errors
///
/// When `DOCKER_TLS_VERIFY` or `DOCKER_CERT_PATH` is set, or `DOCKER_HOST`
/// names a scheme other than `unix://`, `tcp://` or `http://`.
pub fn address(
    docker_host: Option<&str>,
    tls_verify: Option<&str>,
    cert_path: Option<&str>,
) -> anyhow::Result<String> {
    if set(tls_verify).is_some() {
        anyhow::bail!("DOCKER_TLS_VERIFY is set, but sb talks to Docker without TLS");
    }
    if set(cert_path).is_some() {
        anyhow::bail!("DOCKER_CERT_PATH is set, but sb talks to Docker without TLS");
    }
    match set(docker_host) {
        None => Ok(DEFAULT_SOCKET.to_string()),
        // The schemes bollard's `connect_with_host` serves with its
        // default features, checked here on purpose: a clearer message,
        // before any connection, and still refusing TLS and ssh if those
        // features are ever turned on.
        Some(host)
            if ["unix://", "tcp://", "http://"]
                .iter()
                .any(|scheme| host.starts_with(scheme)) =>
        {
            Ok(host.to_string())
        }
        Some(host) => anyhow::bail!(
            "DOCKER_HOST={host} isn't supported: sb talks to Docker over unix://, tcp:// or http:// (no TLS or ssh)"
        ),
    }
}

/// A connected daemon: the client, its address, what its version call
/// said, and the API version every request is sent at.
#[derive(Debug)]
pub struct Daemon {
    /// bollard's client, its version pinned to
    /// [`Daemon::request_version`]. Crate-private: every bollard call
    /// goes through sb-docker's boxed entry points, so one crate
    /// compiles bollard's and hyper's client (ADR-026's amendment).
    pub(crate) docker: Docker,
    pub address: String,
    pub version: Option<String>,
    /// The daemon's own (its newest) API version, as it said.
    pub api_version: Option<String>,
    /// The API version sb's requests are sent at.
    pub request_version: ClientVersion,
}

/// An API version as Docker writes it, `<major>.<minor>`, as bollard's
/// `ClientVersion` (its own parser is crate-private).
fn api_version(text: &str) -> Option<ClientVersion> {
    let (major, minor) = text.split_once('.')?;
    Some(ClientVersion {
        major_version: major.parse().ok()?,
        minor_version: minor.parse().ok()?,
    })
}

/// bollard's request timeout in seconds, its `DEFAULT_TIMEOUT` (bollard
/// 0.22.0 `src/docker.rs`), which it doesn't export: what
/// `Docker::connect_with_host` gives.
const TIMEOUT: u64 = 120;

/// A client for `address` whose every request goes at `version`: bollard
/// 0.22.0's constructors pin the version they are given and put
/// `/v<version>` before each request's path (`ClientVersion`, "the API
/// version to use", and `connect_with_unix`/`connect_with_http`,
/// <https://docs.rs/bollard/0.22.0/bollard/struct.Docker.html#method.connect_with_unix>,
/// <https://docs.rs/bollard/0.22.0/bollard/struct.Docker.html#method.connect_with_http>).
/// The scheme picks the constructor as `connect_with_host` does; that
/// one unpins the version, so it serves only the unversioned fallback.
fn pinned(address: &str, version: &ClientVersion) -> Result<Docker, Error> {
    if address.starts_with("unix://") {
        Docker::connect_with_unix(address, TIMEOUT, version)
    } else if address.starts_with("tcp://") || address.starts_with("http://") {
        Docker::connect_with_http(address, TIMEOUT, version)
    } else {
        Err(Error::UnsupportedURISchemeError {
            uri: address.to_string(),
        })
    }
}

/// The oldest version a 400's message names, as dockerd writes it
/// (`client version X is too old. Minimum supported API version is Y`,
/// its `version.go`; docs/platform-notes/docker-engine-api.md).
fn too_old(err: &Error) -> Option<&str> {
    let Error::DockerResponseServerError {
        status_code: 400,
        message,
    } = err
    else {
        return None;
    };
    message
        .contains("is too old")
        .then(|| message.rsplit("Minimum supported API version is ").next())
        .flatten()
        .map(str::trim)
}

/// Connect to `address` and choose the API version (docker spec, "API
/// version"): the daemon is asked its version at bollard's own
/// (`/v1.57/version` in 0.22.0); a daemon that refuses that (400: older than it, or
/// with its oldest above it) is asked at `/version`, unversioned. Every
/// later request is sent at the daemon's version capped at bollard's; a
/// daemon whose oldest version is above that needs a newer sb. The answer
/// goes to the run log. A failed call ends the run as an unreachable
/// daemon does.
///
/// Why not bollard's `Docker::negotiate_version`: it discards the
/// `/version` answer (sb logs its `Version`) and never reads
/// `MinAPIVersion`, so a daemon whose oldest version is above bollard's
/// would refuse each request instead of getting the newer-sb error. A
/// daemon whose newest version is below bollard's takes two version
/// calls, the refused one and the unversioned one.
///
/// # Errors
///
/// When the client can't be made for `address`, the version can't be
/// had, or the daemon's oldest version is newer than bollard's.
// Boxed (`FutureExt::boxed`,
// <https://docs.rs/futures-util/0.3.34/futures_util/future/trait.FutureExt.html#method.boxed>),
// as `list` is: sb and sb-motd await it, and each compiled its own copy
// of bollard's and hyper's client under it (ADR-026's amendment). Not
// inlined, so no caller's crate gets the wrapper, and with it the
// boxed future's code, back. The box is one allocation per connection.
#[inline(never)]
pub fn connect(address: &str) -> futures_util::future::BoxFuture<'_, anyhow::Result<Daemon>> {
    use futures_util::FutureExt as _;
    connecting(address).boxed()
}

/// [`connect`]'s connection.
async fn connecting(address: &str) -> anyhow::Result<Daemon> {
    let reach = || format!("couldn't reach Docker at {address}");
    let ours = *API_DEFAULT_VERSION;
    let newer_sb = |min: &str| {
        anyhow::anyhow!(
            "Docker's API at {address} starts at {min}, newer than sb's {ours}: a newer sb is needed"
        )
    };
    let asked = pinned(address, &ours).with_context(reach)?.version().await;
    let (answer, fell_back) = match asked {
        Ok(answer) => (answer, false),
        // Refused at bollard's version: the unversioned path, which
        // daemons outside it serve, names the daemon's own.
        Err(
            first @ Error::DockerResponseServerError {
                status_code: 400, ..
            },
        ) => {
            let plain = Docker::connect_with_host(address).with_context(reach)?;
            match plain.version().await {
                Ok(answer) => (answer, true),
                // A daemon past bollard's that serves no unversioned path:
                // its first refusal said how old sb is.
                Err(_) if too_old(&first).is_some() => {
                    return Err(newer_sb(too_old(&first).unwrap_or_default()));
                }
                Err(second) => {
                    return Err(anyhow::Error::new(second)
                        .context(format!("refused at API {ours} ({first}), then unversioned"))
                        .context(format!("couldn't get Docker's version at {address}")));
                }
            }
        }
        Err(err) => {
            return Err(anyhow::Error::new(err)
                .context(format!("couldn't get Docker's version at {address}")));
        }
    };
    let theirs = answer.api_version.as_deref().and_then(api_version);
    let chosen = match theirs {
        Some(theirs) if theirs < ours => theirs,
        // The daemon refused bollard's version and named none of its own:
        // no version would be served.
        None if fell_back => {
            anyhow::bail!("Docker at {address} refused API {ours} and didn't say which it serves")
        }
        // Newer than bollard's, or not said (and bollard's was served).
        Some(_) | None => ours,
    };
    if let Some(min) = answer.min_api_version.as_deref()
        && api_version(min).is_some_and(|oldest| oldest > chosen)
    {
        return Err(newer_sb(min));
    }
    tracing::info!(
        address,
        version = answer.version.as_deref().unwrap_or("unknown"),
        api_version = answer.api_version.as_deref().unwrap_or("unknown"),
        requests = %chosen,
        "docker daemon"
    );
    Ok(Daemon {
        docker: pinned(address, &chosen).with_context(reach)?,
        address: address.to_string(),
        version: answer.version,
        api_version: answer.api_version,
        request_version: chosen,
    })
}

/// An inspect that failed for a reason other than the container being
/// gone: the container's short ID and the cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub short_id: String,
    pub cause: String,
}

/// The error for failed inspects (docker spec, "Errors"): sb-go's
/// headline, then one line per container, `error inspecting container
/// <short ID>: <cause>`, each a cause in cli-core's error block. `None`
/// when nothing failed. Why a chain of contexts for a list: anyhow and
/// cli-core's error block (and the run log's `error.sources`) model one
/// linear chain; a multi-error type would need a cli-core change.
pub fn failures_error(failures: &[Failure]) -> Option<anyhow::Error> {
    let mut lines = failures
        .iter()
        .rev()
        .map(|f| format!("error inspecting container {}: {}", f.short_id, f.cause));
    let last = anyhow::Error::msg(lines.next()?);
    let chain = lines.fold(last, anyhow::Error::context);
    Some(chain.context(format!("failed to inspect {} container(s)", failures.len())))
}

/// What a listing found: the containers' rows ([`Row`]s, or motd's
/// [`Standing`]s), sorted by name, and the failed inspects.
#[derive(Debug)]
pub struct Listing<R = Row> {
    pub rows: Vec<R>,
    pub failures: Vec<Failure>,
}

/// How many inspects run at once (docker spec, "Rows").
const INSPECTS_AT_ONCE: usize = 16;

/// The first API version whose container list says each container's
/// health (Engine API 1.52's `Health` in the list's summary; moby fills
/// it for every container, `none` without a check).
const LIST_HEALTH: ClientVersion = ClientVersion {
    major_version: 1,
    minor_version: 52,
};

/// Which containers a listing inspects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inspects {
    /// Every one, for the log picker's restart counts and times.
    All,
    /// Only those whose row the list doesn't give ([`Row::from_summary`]),
    /// for `ps`'s table and JSON and motd's lines.
    Rest,
}

/// What a listing makes of each container. The row's type says which of
/// the list's fields are read (`Entry`), so none is built from an entry
/// read without a field it shows.
trait FromDocker: Sized {
    /// The list's entry as it is read on a Unix socket.
    type Entry: serde::de::DeserializeOwned + Into<ContainerSummary>;
    /// From the list's entry alone, where that is enough.
    fn listed(summary: &ContainerSummary) -> Option<Self>;
    fn inspected(summary: &ContainerSummary, inspect: &ContainerInspectResponse) -> Self;
    fn name(&self) -> &str;
}

impl FromDocker for Row {
    type Entry = slim::Entry;
    fn listed(summary: &ContainerSummary) -> Option<Self> {
        Row::from_summary(summary)
    }
    fn inspected(summary: &ContainerSummary, inspect: &ContainerInspectResponse) -> Self {
        Row::new(summary, inspect)
    }
    fn name(&self) -> &str {
        &self.name
    }
}

impl FromDocker for Standing {
    type Entry = slim::StandingEntry;
    fn listed(summary: &ContainerSummary) -> Option<Self> {
        Standing::from_summary(summary)
    }
    fn inspected(summary: &ContainerSummary, inspect: &ContainerInspectResponse) -> Self {
        Standing::new(summary, inspect)
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// Every container (`all=true`), each inspected by ID, at most
/// [`INSPECTS_AT_ONCE`] at a time
/// (<https://docs.rs/futures-util/0.3.34/futures_util/stream/trait.StreamExt.html#method.buffer_unordered>);
/// one removed since the list (404) is left out, other failures are kept
/// with the short ID. The rows come back sorted by name, as sb-go.
///
/// # Errors
///
/// When the container list call fails; a failed inspect is kept in the
/// listing instead.
// Boxed (`FutureExt::boxed`,
// <https://docs.rs/futures-util/0.3.34/futures_util/future/trait.FutureExt.html#method.boxed>),
// so sb-docker alone compiles the listing: an `async fn`'s body is
// compiled in each crate that awaits it, bollard's, serde-json's and
// hyper's code under it with it, and sb, sb-tui and sb-motd each had a
// copy (about 0.5 MB of the binary; ADR-026). Not inlined, so link-time
// optimisation can't copy it back. The box is one allocation per
// listing; the commands' instruction counts didn't move (ADR-026).
#[inline(never)]
pub fn list(daemon: &Daemon) -> futures_util::future::BoxFuture<'_, anyhow::Result<Listing>> {
    use futures_util::FutureExt as _;
    listing(daemon, Inspects::All).boxed()
}

/// [`list`] for what `sb docker ps` shows (docker spec, "Rows"):
/// a running container's row comes from the list alone where the list
/// says its health (API 1.52 and later), and only the others are
/// inspected, so a host of running containers costs one request. Those
/// rows carry no restart count and no times ([`Row::from_summary`]); the
/// log picker, which shows them, uses [`list`]. Boxed and not inlined as
/// [`list`] is.
///
/// # Errors
///
/// As [`list`].
#[inline(never)]
pub fn rows(daemon: &Daemon) -> futures_util::future::BoxFuture<'_, anyhow::Result<Listing>> {
    use futures_util::FutureExt as _;
    listing(daemon, Inspects::Rest).boxed()
}

/// [`rows`] for motd: the same containers, requests and failures, the
/// list's labels and ports not read. Boxed and not inlined as [`list`] is.
///
/// # Errors
///
/// As [`list`].
#[inline(never)]
pub fn standings(
    daemon: &Daemon,
) -> futures_util::future::BoxFuture<'_, anyhow::Result<Listing<Standing>>> {
    use futures_util::FutureExt as _;
    listing(daemon, Inspects::Rest).boxed()
}

/// [`list`]'s, [`rows`]'s and [`standings`]' listing.
async fn listing<R: FromDocker>(daemon: &Daemon, inspects: Inspects) -> anyhow::Result<Listing<R>> {
    let started = std::time::Instant::now();
    // Read slim on the daemon's socket (`slim`'s "why not bollard's
    // model"); through bollard's model on `tcp://` and `http://`.
    let slim = daemon.address.strip_prefix("unix://").map(|socket| {
        Requests::new(
            socket,
            daemon.request_version,
            daemon.docker.timeout(),
            INSPECTS_AT_ONCE,
        )
    });
    let summaries = if let Some(slim) = &slim {
        slim.list::<R::Entry>().await
    } else {
        let options = ListContainersOptionsBuilder::default().all(true).build();
        daemon.docker.list_containers(Some(options)).await
    }
    .with_context(|| {
        format!(
            "couldn't list the containers of Docker at {}",
            daemon.address
        )
    })?;
    let listed = summaries.len();
    let mut rows = Vec::new();
    let rest = if inspects == Inspects::Rest && daemon.request_version >= LIST_HEALTH {
        let mut rest = Vec::new();
        for summary in summaries {
            match R::listed(&summary) {
                Some(row) => rows.push(row),
                None => rest.push(summary),
            }
        }
        rest
    } else {
        summaries
    };
    let from_list = rows.len();
    let (inspected, failures) = inspect(&daemon.docker, slim.as_ref(), rest).await;
    rows.extend(
        inspected
            .iter()
            .map(|(summary, inspect)| R::inspected(summary, inspect)),
    );
    // By name, as sb-go.
    rows.sort_by(|a, b| a.name().cmp(b.name()));
    tracing::info!(
        listed,
        from_list,
        inspected = rows.len() - from_list,
        failed = failures.len(),
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "containers listed"
    );
    Ok(Listing { rows, failures })
}

/// Each of `summaries` with its inspect, at most [`INSPECTS_AT_ONCE`] at a
/// time, in the order they finish, and the failures by short ID; one
/// removed since the list is in neither. Through `slim` where there is one
/// and the ID may go into its path, else through bollard.
async fn inspect(
    docker: &Docker,
    slim: Option<&Requests<'_>>,
    summaries: Vec<ContainerSummary>,
) -> (
    Vec<(ContainerSummary, ContainerInspectResponse)>,
    Vec<Failure>,
) {
    let mut answers = stream::iter(summaries)
        .map(|summary| async move {
            let id = summary.id.clone().unwrap_or_default();
            let result = match slim {
                Some(slim) if slim::plain_id(&id) => slim.inspect(&id).await,
                _ => {
                    docker
                        .inspect_container(&id, None::<InspectContainerOptions>)
                        .await
                }
            };
            (summary, id, result)
        })
        .buffer_unordered(INSPECTS_AT_ONCE);
    let mut inspected = Vec::new();
    let mut failures = Vec::new();
    while let Some((summary, id, result)) = answers.next().await {
        match result {
            Ok(inspect) => inspected.push((summary, inspect)),
            Err(Error::DockerResponseServerError {
                status_code: 404, ..
            }) => {
                tracing::debug!(
                    container = short_id(&id),
                    "removed since the list; left out"
                );
            }
            Err(err) => {
                // With its causes: bollard's own message for a transport
                // error names only the client, the reason is in its source.
                let cause = format!("{:#}", anyhow::Error::from(err));
                tracing::warn!(container = short_id(&id), error = %cause, "inspect failed");
                failures.push(Failure {
                    short_id: short_id(&id),
                    cause,
                });
            }
        }
    }
    failures.sort_by(|a, b| a.short_id.cmp(&b.short_id));
    (inspected, failures)
}

#[cfg(test)]
mod tests;
