//! The controller's service check (sb-go's `isServiceExistAndRunning`):
//! its unit file, then `systemctl is-active`.

use tokio_util::sync::CancellationToken;

use super::{ControlError, Controller};

/// How much of `systemctl`'s stderr the run log keeps when the service
/// isn't running: its reason (`System has not been booted with systemd`),
/// not a flood.
const STDERR_TAIL: usize = 500;

impl Controller {
    /// Whether the controller's service is there and running: its unit
    /// file must exist (followed through links, as Go's `os.Stat`), then
    /// `systemctl is-active <unit>` must exit 0 and print `active`. It
    /// runs through exec's `capture` with the check's limit and the step's
    /// token, so a cancellation or the limit stops it as exec stops a group
    /// (SIGTERM, the grace, SIGKILL; exec spec, `capture`), not with a
    /// dropped future's SIGKILL. The answer goes to the run log. Why not a
    /// D-Bus crate (zbus): sb-go runs `systemctl`, found on `PATH`, and no
    /// D-Bus client is in sb's tree.
    ///
    /// # Errors
    ///
    /// - [`ControlError::NoService`]: the unit file doesn't exist.
    /// - [`ControlError::Stat`]: it can't be looked at (a path through a
    ///   regular file, a loop of links), `systemctl` not run.
    /// - [`ControlError::NotRunning`]: any other exit, answer or signal, a
    ///   `systemctl` that can't start, or one past the limit.
    /// - [`ControlError::Interrupted`]: the token was cancelled meanwhile.
    pub async fn check_service(&self, token: &CancellationToken) -> Result<(), ControlError> {
        // `fs::exists`: `metadata` (links followed) with ENOENT alone as
        // `false`, as only ENOENT is Go's `ErrNotExist`
        // (<https://doc.rust-lang.org/1.100.0/std/fs/fn.exists.html>).
        match std::fs::exists(&self.unit_file) {
            Ok(true) => {}
            Ok(false) => return Err(ControlError::NoService),
            Err(err) => {
                return Err(ControlError::Stat(sb_cli_core::config::escape_controls(
                    &format!("stat {}: {err}", self.unit_file.display()),
                )));
            }
        }
        // Read before any `check`, branching on the ending (exec spec,
        // decision 9).
        let ran = sb_exec::Cmd::new(self.systemctl.clone())
            .arg("is-active")
            .arg(super::UNIT)
            .timeout(self.check_timeout)
            .capture(token)
            .await;
        let ran = match ran {
            Ok(ran) => ran,
            Err(err) => {
                tracing::info!(
                    cause = %sb_cli_core::config::escape_controls(&err.to_string()),
                    "controller service not running"
                );
                return Err(ControlError::NotRunning);
            }
        };
        let answer = sb_cli_core::config::escape_controls(ran.stdout.trim());
        match ran.outcome.ending {
            sb_exec::Ending::Exited(0) if ran.stdout.trim() == "active" => {
                tracing::info!(answer = %answer, "controller service ready");
                Ok(())
            }
            sb_exec::Ending::Interrupted => Err(ControlError::Interrupted),
            ending => {
                let stderr: String = ran.stderr.trim().chars().take(STDERR_TAIL).collect();
                tracing::info!(
                    outcome = %ending.reason(),
                    answer = %answer,
                    stderr = %sb_cli_core::config::escape_controls(&stderr),
                    "controller service not running"
                );
                Err(ControlError::NotRunning)
            }
        }
    }
}

#[cfg(test)]
mod tests;
