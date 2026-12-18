//! `sb docker ps --json` (docker spec, decisions 2, 15 and 16): one
//! object on one line of compact JSON, keys in a fixed order: `schema`,
//! the rows, and the inspects that failed.

use serde::Serialize;

use crate::connect::Failure;
use crate::ps::Row;

/// The document (cli-core spec, `--json`).
#[derive(Serialize)]
struct Document<'a> {
    schema: u32,
    containers: Vec<Container<'a>>,
    errors: Vec<InspectError<'a>>,
}

/// One failed inspect: the container's short ID and the cause, as the
/// error block's line names them.
#[derive(Serialize)]
struct InspectError<'a> {
    id: &'a str,
    error: &'a str,
}

/// One container, in the documented key order (serde keeps the fields'
/// order). Fields are only ever added (scripts depend on them).
#[derive(Serialize)]
struct Container<'a> {
    name: &'a str,
    id: &'a str,
    state: &'a str,
    health: Option<&'a str>,
    exit_code: i64,
    oom_killed: bool,
    status: &'a str,
    role: &'static str,
    traefik_ports: &'a [String],
    bindings: Vec<Binding<'a>>,
}

/// One binding: the address as Docker gives it, ports as numbers (`null`
/// for one that isn't a number).
#[derive(Serialize)]
struct Binding<'a> {
    host_ip: &'a str,
    host_port: Option<u16>,
    container_port: Option<u16>,
    protocol: &'a str,
}

/// The rows and the failed inspects as the spec's JSON: one line of
/// compact JSON with every control character escaped (cli-core's
/// `json::line`).
#[must_use]
pub fn json(rows: &[Row], failures: &[Failure]) -> String {
    let containers: Vec<Container<'_>> = rows
        .iter()
        .map(|row| Container {
            name: &row.name,
            id: &row.id,
            state: &row.state,
            health: row.health.as_deref(),
            exit_code: row.exit_code,
            oom_killed: row.oom_killed,
            status: &row.status,
            role: row.role.name(),
            traefik_ports: &row.traefik,
            bindings: row
                .bindings
                .iter()
                .map(|b| Binding {
                    host_ip: &b.host_ip,
                    host_port: b.host_port.parse().ok(),
                    container_port: b.container_port.parse().ok(),
                    protocol: &b.protocol,
                })
                .collect(),
        })
        .collect();
    let errors = failures
        .iter()
        .map(|failure| InspectError {
            id: &failure.short_id,
            error: &failure.cause,
        })
        .collect();
    sb_cli_core::json::line(&Document {
        schema: 1,
        containers,
        errors,
    })
}

#[cfg(test)]
mod tests;
