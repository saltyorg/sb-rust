//! Services (motd spec, Sections; decision 14): host's service list with
//! motd.yml's `systemd` additions and display names, written as sb-go's
//! `GetSystemdServicesInfo` writes it (`motd/systemd.go`).
//!
//! Library-backed: the list is sb-host's `Systemd::services` (systemd's
//! manager over D-Bus, ADR-032), its durations sb-host's
//! `format_duration` and `format_next_in`; the time is jiff's. motd's own
//! code is sb-go's display names, sort and line texts (domain logic), and
//! the names and states from systemd go through term-ui's `DisplayText`
//! (decision 24).

use serde_json::json;

use crate::Out;
use std::collections::BTreeMap;

use jiff::Timestamp;
use sb_host::systemd::{Service, Systemd, Timed, format_duration, format_next_in, with_additional};
use tokio_util::sync::CancellationToken;

use crate::Paint;
use crate::config;
use crate::text::one_line;

/// sb-go's prefix of the units Saltbox manages, cut from a name it has
/// no display name for.
const MANAGED_PREFIX: &str = "saltbox_managed_";

/// sb-go's `defaultDisplayNames`.
const DEFAULT_NAMES: [(&str, &str); 5] = [
    ("docker", "Docker"),
    (
        "saltbox_managed_docker_controller",
        "Saltbox Docker Controller",
    ),
    (
        "saltbox_managed_docker_controller_helper",
        "Saltbox Docker Controller Helper",
    ),
    (
        "saltbox_managed_docker_update_hosts",
        "Saltbox Docker Hosts Manager",
    ),
    ("saltbox_managed_mergerfs", "Mergerfs"),
];

/// Services: hidden when motd.yml's `systemd` has `enabled: false`;
/// otherwise the services that sb-go's default filters and motd.yml's
/// `additional_services` match (sb-host's `with_additional`), one line
/// each, sorted by display name, or an error line. Without a usable
/// motd.yml (none, or one with issues) the default filters and names
/// apply (decision 3). `token` is the section's cap: cancelling it ends
/// every bus call.
pub async fn services(
    systemd: &Systemd,
    settings: Option<&config::Systemd>,
    paint: &Paint,
    token: &CancellationToken,
) -> Out {
    if settings.is_some_and(|settings| !settings.enabled) {
        return Out::value(String::new(), json!({}));
    }
    let additional = settings.map_or(&[][..], |s| s.additional_services.as_slice());
    let filters = with_additional(additional);
    // Only an active service's line shows a runtime (`Service::runtime`),
    // and only non-active services show their timer's next run.
    match systemd
        .services_timed(&filters, Timed::Runtime, token)
        .await
    {
        Ok(found) => {
            let names = settings.map(|s| &s.display_names);
            lines(&found, names, Timestamp::now(), paint)
        }
        Err(err) => {
            tracing::warn!(error = %err, "systemd services not listed");
            Out::error(paint.error(&format!(
                "Error: {}",
                one_line(format!("error getting services: {err}").as_bytes())
            )))
        }
    }
}

/// One line per service, sorted by display name (byte order, as Go's
/// `<`), each name padded to the longest; empty for none.
///
/// Its `--json` value (motd spec, `--json`) is `{services: [{name,
/// display, state, status}]}` in the lines' order: the unit's name, the
/// name shown, systemd's active state and the status as the line shows
/// it.
fn lines(
    found: &[Service],
    names: Option<&BTreeMap<String, String>>,
    now: Timestamp,
    paint: &Paint,
) -> Out {
    let mut shown: Vec<(String, &Service)> = found
        .iter()
        .map(|service| (display_name(&service.name, names), service))
        .collect();
    // Stable, so equal display names keep sb-host's order by unit name.
    shown.sort_by(|a, b| a.0.cmp(&b.0));
    // sb-go pads by bytes (`len`), as here; std's `{:<width$}` would
    // count chars.
    let width = shown.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    let mut services = Vec::with_capacity(shown.len());
    let line = shown
        .iter()
        .map(|(name, service)| {
            let pad = " ".repeat(width - name.len());
            let status = status(service, now, paint);
            services.push(json!({
                "name": one_line(service.name.as_bytes()),
                "display": name,
                "state": one_line(service.active.as_bytes()),
                "status": status,
            }));
            format!("{name}{pad}   {status}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    Out::value(line, json!({ "services": services }))
}

/// sb-go's `getDisplayName`: motd.yml's name, then sb-go's own, then the
/// name without `saltbox_managed_`, then the name; made safe to draw.
fn display_name(name: &str, names: Option<&BTreeMap<String, String>>) -> String {
    let chosen = names
        .and_then(|names| names.get(name).map(String::as_str))
        .or_else(|| {
            DEFAULT_NAMES
                .iter()
                .find(|(unit, _)| *unit == name)
                .map(|(_, shown)| *shown)
        })
        .unwrap_or_else(|| name.strip_prefix(MANAGED_PREFIX).unwrap_or(name));
    one_line(chosen.as_bytes())
}

/// sb-go's `formatServiceLine` status: `active/<sub> • <runtime>` in the
/// success colour, `failed` in the error colour, an inactive service's
/// timer (`scheduled • timer …`, `inactive • timer …`, `• next in …`),
/// and any other state in the warning colour.
fn status(service: &Service, now: Timestamp, paint: &Paint) -> String {
    let active = one_line(service.active.as_bytes());
    let sub = one_line(service.sub.as_bytes());
    match active.as_str() {
        "active" => {
            let mut status = joined(&active, &sub);
            if let Some(runtime) = service.runtime(now) {
                status = format!("{status} • {}", format_duration(runtime));
            }
            paint.success(&status)
        }
        "failed" => paint.error("failed"),
        "inactive" => match &service.timer {
            Some(timer) => {
                let timer_active = one_line(timer.active.as_bytes());
                let state = joined(&timer_active, &one_line(timer.sub.as_bytes()));
                let scheduled = timer_active == "active";
                let mut status = if scheduled {
                    format!("scheduled • timer {state}")
                } else {
                    format!("inactive • timer {state}")
                };
                let next = format_next_in(timer.next, now);
                if !next.is_empty() {
                    status = format!("{status} • next in {next}");
                }
                if scheduled {
                    paint.success(&status)
                } else {
                    paint.warning(&status)
                }
            }
            None => paint.warning("inactive"),
        },
        _ => paint.warning(&active),
    }
}

/// `state/sub`, or `state` when the sub state is empty or the same.
fn joined(state: &str, sub: &str) -> String {
    if sub.is_empty() || sub == state {
        state.to_string()
    } else {
        format!("{state}/{sub}")
    }
}

#[cfg(test)]
mod tests;
