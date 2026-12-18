//! The service status rule (tui spec, "Service status"): a pure function
//! from sb-host's service record to the picker's symbol, text, role and
//! attention flag. host assumption 4 puts the rule here (tui decision 9).
//! It started as proto-logs' `classify_unit`; where the two differ, the
//! spec's table wins (a disabled leftover is Warn here, Problem there).

use std::time::Duration;

use jiff::Timestamp;
use sb_cli_core::theme::Role;
use sb_host::systemd::{Service, format_duration, format_next_in};

/// A source's status in the picker: the symbol drawn before the text, the
/// text, its role, and whether the source belongs under Needs attention.
/// The words alone tell the states apart, without colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub symbol: char,
    pub text: String,
    pub role: Role,
    pub attention: bool,
}

impl Status {
    fn new(symbol: char, text: impl Into<String>, role: Role) -> Self {
        Self {
            symbol,
            text: text.into(),
            role,
            attention: false,
        }
    }

    fn needing_attention(mut self) -> Self {
        self.attention = true;
        self
    }
}

/// `service`'s status at `now`, by the tui spec's table, first row that
/// fits:
///
/// | Facts | Symbol and text | Role | Attention |
/// |---|---|---|---|
/// | active `failed` | `✗ failed 2h 5m ago` (`✗ failed` without a time) | Problem | yes |
/// | sub `auto-restart` | `↻ restarting` | Problem | yes |
/// | `active`/`running` | `✓ running · 2d 3h` (`✓ running` without a time) | Ok | no |
/// | `active`/`exited` | `✓ finished` | Ok | no |
/// | `active`/other sub | `✓ <sub>` | Ok | no |
/// | `activating` | `◌ starting` | Warn | no |
/// | `deactivating` | `◌ stopping` | Warn | no |
/// | `inactive`, unit file `disabled`, no timer run due | `! disabled · not cleaned up` | Warn | yes |
/// | `inactive` with a timer's next run | `✓ scheduled · next run in 3h` | Ok | no |
/// | `inactive` otherwise | `○ stopped` | Idle | no |
/// | any other active state | `◌ <state>` | Warn | no |
///
/// "Ago" is `now` minus `StateChangeTimestamp`, the running time
/// sb-host's `Service::runtime` (`now` minus `ActiveEnterTimestamp`); a
/// time ahead of `now` (a clock moved
/// back) counts as zero. The next run is sb-host's `format_next_in`, so a
/// run already due reads `next run soon`. Durations are sb-host's
/// `format_duration`, so the picker and motd write times alike.
#[must_use]
pub fn service_status(service: &Service, now: Timestamp) -> Status {
    let since = |time: Option<Timestamp>| time.map(|time| format_duration(elapsed(time, now)));
    let next_run = service.timer.as_ref().and_then(|timer| timer.next);
    match (service.active.as_str(), service.sub.as_str()) {
        ("failed", _) => match since(service.state_change) {
            Some(ago) => Status::new('✗', format!("failed {ago} ago"), Role::Problem),
            None => Status::new('✗', "failed", Role::Problem),
        }
        .needing_attention(),
        (_, "auto-restart") => Status::new('↻', "restarting", Role::Problem).needing_attention(),
        ("active", "running") => match service.runtime(now).map(format_duration) {
            Some(up) => Status::new('✓', format!("running · {up}"), Role::Ok),
            None => Status::new('✓', "running", Role::Ok),
        },
        ("active", "exited") => Status::new('✓', "finished", Role::Ok),
        ("active", sub) => Status::new('✓', sub, Role::Ok),
        ("activating", _) => Status::new('◌', "starting", Role::Warn),
        ("deactivating", _) => Status::new('◌', "stopping", Role::Warn),
        ("inactive", _) => match next_run {
            Some(next) => {
                // sb-host's text: `soon` for a run already due.
                let when = match format_next_in(Some(next), now) {
                    soon if soon == "soon" => "next run soon".to_owned(),
                    left => format!("next run in {left}"),
                };
                Status::new('✓', format!("scheduled · {when}"), Role::Ok)
            }
            // A disabled unit that neither runs nor waits for a timer is
            // left over from an app that wasn't cleaned up.
            None if service.unit_file_state.as_deref() == Some("disabled") => {
                Status::new('!', "disabled · not cleaned up", Role::Warn).needing_attention()
            }
            None => Status::new('○', "stopped", Role::Idle),
        },
        (other, _) => Status::new('◌', other, Role::Warn),
    }
}

/// `now` minus `then`, zero when `then` is ahead (a clock moved back).
fn elapsed(then: Timestamp, now: Timestamp) -> Duration {
    Duration::try_from(now.duration_since(then)).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests;
