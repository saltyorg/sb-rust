//! `sb docker ps`'s rules (docker spec, "`sb docker ps` behaviour"): the
//! status rule, sb-go's Traefik rule, the binding format and order, and the
//! display name. Pure functions over bollard's model types.

use std::collections::HashMap;
use std::fmt::Write as _;

use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

use bollard::models::{
    ContainerInspectResponse, ContainerState, ContainerStateStatusEnum as Status, ContainerSummary,
    ContainerSummaryHealthStatusEnum as ListHealth, ContainerSummaryStateEnum as ListState,
    HealthStatusEnum as Health, PortMap, PortSummary,
};
use jiff::Timestamp;
use sb_cli_core::theme::Role;
use sb_term_ui::{Cell, Table};

/// A container's status text and the role it is drawn in: sb-go's wording,
/// but an exit code decides whether a stopped container is a problem
/// (proto-inline review), and a failed first start (created with an error,
/// moby's daemon/start.go) is one. The text alone tells the states apart.
/// `stopped`, which Podman's Docker API sends and bollard reads since
/// 0.22.0 (fussybeaver/bollard#850), is a stopped container as `exited`
/// is, under its own word. bollard's state enum has no catch-all, so an
/// unknown state fails deserialisation (the list call or that inspect;
/// docker spec); an empty or absent one reads `unknown`.
#[must_use]
pub fn status(state: &ContainerState) -> (String, Role) {
    let health = state.health.as_ref().and_then(|h| h.status);
    let exit_code = state.exit_code.unwrap_or_default();
    let failed_start = state.error.as_deref().is_some_and(|e| !e.is_empty());
    match state.status {
        Some(Status::RUNNING) => match health {
            Some(Health::HEALTHY) => ("running (healthy)".into(), Role::Ok),
            Some(Health::STARTING) => ("running (starting)".into(), Role::Warn),
            Some(Health::UNHEALTHY) => ("running (unhealthy)".into(), Role::Problem),
            Some(Health::NONE | Health::EMPTY) | None => ("running".into(), Role::Ok),
        },
        Some(word @ (Status::EXITED | Status::STOPPED)) if state.oom_killed == Some(true) => {
            (format!("{word} (out of memory)"), Role::Problem)
        }
        Some(word @ (Status::EXITED | Status::STOPPED)) if exit_code != 0 => {
            (format!("{word} (code {exit_code})"), Role::Problem)
        }
        Some(word @ (Status::EXITED | Status::STOPPED)) => (word.to_string(), Role::Idle),
        Some(Status::CREATED) if failed_start => {
            ("created (failed to start)".into(), Role::Problem)
        }
        Some(Status::CREATED) => ("created".into(), Role::Idle),
        Some(Status::PAUSED) => ("paused".into(), Role::Idle),
        Some(Status::RESTARTING) => ("restarting".into(), Role::Problem),
        Some(Status::DEAD) => ("dead".into(), Role::Problem),
        Some(Status::REMOVING) => ("removing".into(), Role::Warn),
        Some(Status::STOPPING) => ("stopping".into(), Role::Warn),
        Some(Status::EMPTY) | None => ("unknown".into(), Role::Warn),
    }
}

/// The ports Traefik routes to, from Saltbox's labels: sb-go's rule
/// (`traefik.http.services.<name>.loadbalancer.server.port`, skipping the
/// `-http` redirect services, more than three dot-separated parts), with
/// empty values dropped, deduplicated, numbers in numeric order and then
/// any other text (Go's map order made sb-go's vary).
#[must_use]
pub fn traefik_ports<S: std::hash::BuildHasher>(
    labels: &HashMap<String, String, S>,
) -> Vec<String> {
    let mut ports: Vec<&String> = labels
        .iter()
        .filter(|(key, value)| {
            crate::slim::service_port(key)
                && key.contains(".loadbalancer.server.port")
                && !key.contains("-http")
                // sb-go's `len(parts) > 3`, kept for parity: the two
                // substring checks above already imply more than three parts.
                && key.split('.').count() > 3
                && !value.is_empty()
        })
        .map(|(_, value)| value)
        .collect();
    ports.sort_by_key(|p| (number(p), p.as_str()));
    ports.dedup();
    ports.into_iter().cloned().collect()
}

/// One host port binding, as Docker gives it (an unset address as
/// `0.0.0.0`, as sb-go shows it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub host_ip: String,
    pub host_port: String,
    pub container_port: String,
    pub protocol: String,
}

impl Binding {
    fn is_ipv6(&self) -> bool {
        self.host_ip.parse::<Ipv6Addr>().is_ok()
    }

    /// The container port and protocol as Docker writes them (`80/tcp`).
    fn container(&self) -> String {
        if self.protocol.is_empty() {
            self.container_port.clone()
        } else {
            format!("{}/{}", self.container_port, self.protocol)
        }
    }
}

/// A port's number for ordering; anything else sorts after every number.
fn number(port: &str) -> u64 {
    port.parse::<u32>().map_or(u64::MAX, u64::from)
}

/// The container's host port bindings, from the inspect's `PortMap`:
/// those with a host port, ordered by container port number, then
/// protocol, then IPv4 before IPv6, then address, then host port (docker
/// spec, Port Bindings).
#[must_use]
pub fn bindings(ports: &PortMap) -> Vec<Binding> {
    let found: Vec<Binding> = ports
        .iter()
        .flat_map(|(port, list)| {
            let (container_port, protocol) = port.split_once('/').unwrap_or((port, ""));
            list.iter().flatten().filter_map(move |b| {
                let host_port = b.host_port.clone().filter(|p| !p.is_empty())?;
                let host_ip = b
                    .host_ip
                    .clone()
                    .filter(|ip| !ip.is_empty())
                    .unwrap_or_else(|| "0.0.0.0".into());
                Some(Binding {
                    host_ip,
                    host_port,
                    container_port: container_port.into(),
                    protocol: protocol.into(),
                })
            })
        })
        .collect();
    in_order(found)
}

/// The same bindings from the list's `PortSummary` entries, which moby
/// makes one per binding of the same `PortMap` (`daemon/container/view.go`):
/// an entry without a host port (an exposed port, or a routed one, port
/// 0) is left out, as the inspect's empty host port is; an empty address
/// reads `0.0.0.0` as there.
#[must_use]
pub fn listed_bindings(ports: &[PortSummary]) -> Vec<Binding> {
    let found: Vec<Binding> = ports
        .iter()
        .filter_map(|port| {
            let host_port = port.public_port.filter(|p| *p != 0)?;
            Some(Binding {
                host_ip: port
                    .ip
                    .clone()
                    .filter(|ip| !ip.is_empty())
                    .unwrap_or_else(|| "0.0.0.0".into()),
                host_port: host_port.to_string(),
                container_port: port.private_port.to_string(),
                protocol: port.typ.map_or_default(|typ| typ.to_string()),
            })
        })
        .collect();
    in_order(found)
}

/// `found` in the Port Bindings column's order.
fn in_order(mut found: Vec<Binding>) -> Vec<Binding> {
    // `IpAddr`'s order puts every IPv4 address before any IPv6 one and
    // compares addresses numerically (one that doesn't parse sorts first;
    // Docker gives none); the raw strings break the last ties, so the order
    // never depends on the map's.
    found.sort_by_cached_key(|b| {
        (
            number(&b.container_port),
            b.protocol.clone(),
            b.host_ip.parse::<IpAddr>().ok(),
            number(&b.host_port),
            b.host_ip.clone(),
            b.container_port.clone(),
            b.host_port.clone(),
        )
    });
    found
}

/// The Port Bindings column's lines: sb-go's `ip:host->port/proto`, every
/// IPv6 address bracketed (sb-go brackets only `::`). The host and
/// container ports are padded to one width, so the part after the address
/// is the same width on every line and the arrows line up in the table's
/// right-aligned column (term-ui aligns each line of a cell on its own).
#[must_use]
pub fn binding_lines(bindings: &[Binding]) -> Vec<String> {
    let host_width = bindings
        .iter()
        .map(|b| b.host_port.len())
        .max()
        .unwrap_or(0);
    let container_width = bindings
        .iter()
        .map(|b| b.container().len())
        .max()
        .unwrap_or(0);
    bindings
        .iter()
        .map(|b| {
            let ip = if b.is_ipv6() {
                format!("[{}]", b.host_ip)
            } else {
                b.host_ip.clone()
            };
            format!(
                "{ip}:{:>host_width$}->{:>container_width$}",
                b.host_port,
                b.container()
            )
        })
        .collect()
}

/// The Container column: the first name without its leading `/`, else the
/// short ID (sb-go's `containerDisplayName`).
pub fn display_name(id: &str, names: &[String]) -> String {
    names
        .first()
        .map(|name| name.strip_prefix('/').unwrap_or(name))
        .filter(|name| !name.is_empty())
        .map_or_else(|| short_id(id), str::to_string)
}

/// The first 12 characters of an ID, `unknown` when empty (sb-go's
/// `shortContainerID`).
#[must_use]
pub fn short_id(id: &str) -> String {
    match id {
        "" => "unknown".into(),
        id => id.chars().take(12).collect(),
    }
}

/// One container's row: what the table and the JSON show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub id: String,
    pub state: String,
    pub health: Option<String>,
    pub exit_code: i64,
    pub oom_killed: bool,
    pub status: String,
    pub role: Role,
    pub traefik: Vec<String>,
    pub bindings: Vec<Binding>,
    /// How often Docker restarted it (`RestartCount`).
    pub restart_count: i64,
    /// When it was created (`Created`). This and the two times below are
    /// `None` for Docker's zero time (never) and for a value that doesn't
    /// parse.
    pub created: Option<Timestamp>,
    /// When it last started (`State.StartedAt`).
    pub started_at: Option<Timestamp>,
    /// When it last stopped (`State.FinishedAt`).
    pub finished_at: Option<Timestamp>,
}

impl Row {
    /// The row for a container from the list (`summary`: its ID and names,
    /// as sb-go) and its inspect (state, labels, bindings).
    pub fn new(summary: &ContainerSummary, inspect: &ContainerInspectResponse) -> Self {
        let id = summary.id.clone().unwrap_or_default();
        let names = summary.names.as_deref().unwrap_or_default();
        let default_state = ContainerState::default();
        let state = inspect.state.as_ref().unwrap_or(&default_state);
        let (status, role) = status(state);
        let labels = inspect
            .config
            .as_ref()
            .and_then(|config| config.labels.as_ref());
        let ports = inspect
            .network_settings
            .as_ref()
            .and_then(|settings| settings.ports.as_ref());
        Row {
            name: display_name(&id, names),
            state: state.status.map_or_default(|s| s.to_string()),
            health: health_word(state),
            exit_code: state.exit_code.unwrap_or_default(),
            oom_killed: state.oom_killed.unwrap_or_default(),
            status,
            role,
            traefik: labels.map_or_default(traefik_ports),
            bindings: ports.map_or_default(bindings),
            restart_count: inspect.restart_count.unwrap_or_default(),
            created: inspect.created.as_deref().and_then(docker_time),
            started_at: state.started_at.as_deref().and_then(docker_time),
            finished_at: state.finished_at.as_deref().and_then(docker_time),
            id,
        }
    }

    /// A running container's row from its list entry alone, where the
    /// entry says its health (Engine API 1.52 and later; the caller checks
    /// the version), with [`status`]'s text and role: the same row as
    /// [`Row::new`]'s but for the restart count (0) and the times (none),
    /// which only the inspect has. A running container's exit code is 0
    /// and it wasn't killed for memory (moby's `setRunning` clears both).
    /// `None` for any other container, or an entry without its health:
    /// that one needs its inspect.
    #[must_use]
    pub fn from_summary(summary: &ContainerSummary) -> Option<Self> {
        let state = running(summary)?;
        let (status, role) = status(&state);
        let id = summary.id.clone().unwrap_or_default();
        let names = summary.names.as_deref().unwrap_or_default();
        Some(Row {
            name: display_name(&id, names),
            state: Status::RUNNING.to_string(),
            health: health_word(&state),
            exit_code: 0,
            oom_killed: false,
            status,
            role,
            traefik: summary.labels.as_ref().map_or_default(traefik_ports),
            bindings: summary.ports.as_deref().map_or_default(listed_bindings),
            restart_count: 0,
            created: None,
            started_at: None,
            finished_at: None,
            id,
        })
    }
}

/// What motd shows of a container: its name and its state, with
/// [`status`]'s text and role. It has no ports, traefik or published, so
/// the list is read without them for it and none can be shown as "none";
/// [`Row`] has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub name: String,
    pub state: String,
    pub status: String,
    pub role: Role,
}

impl Standing {
    /// From the list's entry and the inspect, as [`Row::new`].
    #[must_use]
    pub fn new(summary: &ContainerSummary, inspect: &ContainerInspectResponse) -> Self {
        Self::of(
            summary,
            inspect.state.as_ref().unwrap_or(&ContainerState::default()),
        )
    }

    /// From the list's entry alone, for the containers [`Row::from_summary`]
    /// gives a row for.
    #[must_use]
    pub fn from_summary(summary: &ContainerSummary) -> Option<Self> {
        running(summary).map(|state| Self::of(summary, &state))
    }

    fn of(summary: &ContainerSummary, state: &ContainerState) -> Self {
        let (status, role) = status(state);
        Self {
            name: display_name(
                summary.id.as_deref().unwrap_or_default(),
                summary.names.as_deref().unwrap_or_default(),
            ),
            state: state.status.map_or_default(|s| s.to_string()),
            status,
            role,
        }
    }
}

/// A running container's state as the list's entry gives it, with its
/// health; `None` for any other container, or an entry without its health.
fn running(summary: &ContainerSummary) -> Option<ContainerState> {
    if summary.state != Some(ListState::RUNNING) {
        return None;
    }
    let health = match summary.health.as_ref()?.status? {
        ListHealth::HEALTHY => Health::HEALTHY,
        ListHealth::STARTING => Health::STARTING,
        ListHealth::UNHEALTHY => Health::UNHEALTHY,
        ListHealth::NONE => Health::NONE,
        ListHealth::EMPTY => Health::EMPTY,
    };
    Some(ContainerState {
        status: Some(Status::RUNNING),
        health: Some(bollard::models::Health {
            status: Some(health),
            ..bollard::models::Health::default()
        }),
        ..ContainerState::default()
    })
}

/// Docker's health word; `none` and empty mean no health check (docker
/// spec).
fn health_word(state: &ContainerState) -> Option<String> {
    state
        .health
        .as_ref()
        .and_then(|h| h.status)
        .filter(|h| !matches!(h, Health::NONE | Health::EMPTY))
        .map(|h| h.to_string())
}

/// One of the inspect's RFC 3339 times, parsed with jiff
/// (<https://docs.rs/jiff/1.1.1/jiff/struct.Timestamp.html#impl-FromStr-for-Timestamp>).
/// Docker's zero time, `0001-01-01T00:00:00Z` (Go's zero `time.Time`),
/// means never: `None`, as is anything that doesn't parse.
fn docker_time(text: &str) -> Option<Timestamp> {
    /// `0001-01-01T00:00:00Z` in Unix seconds.
    const ZERO: Timestamp = Timestamp::constant(-62_135_596_800, 0);
    text.parse().ok().filter(|time| *time != ZERO)
}

/// A container's status in the log picker (tui spec, "Container
/// status"): `ps`'s text with its time and restart details, the symbol
/// drawn before it, its role, and whether it belongs in Needs attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerStatus {
    pub symbol: char,
    pub text: String,
    pub role: Role,
    pub attention: bool,
}

/// How long a container counts as just restarted (the 10-minute rule).
const RECENT_RESTART: Duration = Duration::from_mins(10);

/// `row`'s status in the log picker at `now` (the docker spec's picker
/// status): [`status`]'s text and role, then
/// - running: ` · up <duration>`; restarted and up for less than 10
///   minutes, ` · restarted N× · up <duration>`, `↻`, role Problem;
/// - exited or dead: ` · <duration> ago`;
/// - restarting: ` (N×)`, `↻`.
///
/// A time Docker doesn't give leaves its part out. `format` writes the
/// durations (the picker passes sb-host's, so motd and the picker write
/// times alike; sb-docker doesn't depend on sb-host). Attention is role
/// Problem.
pub fn picker_status(
    row: &Row,
    now: Timestamp,
    format: impl Fn(Duration) -> String,
) -> PickerStatus {
    let since = |time: Option<Timestamp>| time.map(|time| elapsed(time, now));
    let mut text = row.status.clone();
    let mut role = row.role;
    let mut cycling = false;
    match row.state.as_str() {
        "running" => {
            if let Some(up) = since(row.started_at) {
                if row.restart_count > 0 && up < RECENT_RESTART {
                    let _ = write!(text, " · restarted {}×", row.restart_count);
                    role = Role::Problem;
                    cycling = true;
                }
                let _ = write!(text, " · up {}", format(up));
            }
        }
        "exited" | "dead" => {
            if let Some(ago) = since(row.finished_at) {
                let _ = write!(text, " · {} ago", format(ago));
            }
        }
        "restarting" => {
            let _ = write!(text, " ({}×)", row.restart_count);
            cycling = true;
        }
        _ => {}
    }
    let symbol = if cycling {
        '↻'
    } else {
        match role {
            Role::Ok => '✓',
            Role::Problem => '✗',
            Role::Warn => '◌',
            // `status` gives only the four state roles; Idle and anything
            // else read as stopped.
            _ => '○',
        }
    };
    PickerStatus {
        symbol,
        text,
        role,
        attention: role == Role::Problem,
    }
}

/// `now` minus `then`, zero when `then` is ahead (a clock moved back).
fn elapsed(then: Timestamp, now: Timestamp) -> Duration {
    Duration::try_from(now.duration_since(then)).unwrap_or(Duration::ZERO)
}

/// The table in sb-go's columns: headings centred and bold (term-ui), the
/// port columns right-aligned, each status in its role, the bindings one
/// per line (on a narrow terminal each wraps at any character, not at its
/// padding), columns capped at 100 as sb-go.
#[must_use]
pub fn table(rows: &[Row]) -> Table {
    let mut table = Table::new(["Container", "Status", "Traefik Port", "Port Bindings"])
        .right_align(2)
        .right_align(3)
        .wrap_anywhere(3)
        .max_column_width(100);
    for row in rows {
        table.row([
            Cell::new(row.name.clone()),
            Cell::new(row.status.clone()).role(row.role),
            Cell::new(
                row.traefik
                    .iter()
                    .map(|port| one_short_line(port))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Cell::new(binding_lines(&row.bindings).join("\n")),
        ]);
    }
    table
}

/// A Traefik value as the table shows it: one line (newline and carriage
/// return as spaces) of at most 64 characters, cut with `…` (a port is
/// at most five digits; a label is the image's text). `--json` keeps it
/// whole. Why not console's `truncate_str`
/// (<https://docs.rs/console/0.16.6/console/fn.truncate_str.html>): it
/// counts display width, not characters, and console is only a
/// dev-dependency of sb-docker; the cell is sanitized by `Table` anyway.
fn one_short_line(value: &str) -> String {
    const MAX: usize = 64;
    let line: String = value
        .chars()
        .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
        .collect();
    if line.chars().count() <= MAX {
        return line;
    }
    let mut cut: String = line.chars().take(MAX - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests;
