//! Package Status and Reboot Status (motd spec, Sections), as sb-go
//! reads them (`motd/info.go:372-622`):
//! - Package Status: update-notifier's `updates-available` file, then its
//!   `apt-check --human-readable --no-esm-messages`, then `apt list
//!   --upgradable`;
//! - Reboot Status: update-notifier's `/var/run/reboot-required` and
//!   `.pkgs` (sb-go then ran its `update-motd-reboot-required` script,
//!   which prints that same file when it is there, so without the file
//!   it printed nothing: Difference 37).
//!
//! Every child runs through sb-exec's `Cmd` under sb-go's 5 s
//! (`motd/utils.go`, `ExecCommand`), and its text through term-ui's
//! `DisplayText`. The texts are update-notifier's own, so they are
//! matched as sb-go matches them, not parsed: no crate reads them.

use serde_json::json;

use crate::Out;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sb_exec::{Cmd, Ending};
use tokio_util::sync::CancellationToken;

use crate::Paint;
use crate::text::{block, one_line};

/// sb-go's limit for each child (`motd/utils.go`, `ExecCommand`; motd
/// decision 11).
pub const CHILD_TIMEOUT: Duration = Duration::from_secs(5);

/// update-notifier's files and scripts; the tests point them at a
/// temporary directory (motd spec, Testing, "Children").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// The summary apt's daily update leaves for the MOTD.
    pub updates_available: PathBuf,
    /// update-notifier's counter, asked when the summary says nothing.
    pub apt_check: PathBuf,
    /// apt itself, the last source (found on `PATH`).
    pub apt: PathBuf,
    /// Its flag that a reboot is needed.
    pub reboot_required: PathBuf,
    /// The packages that asked for it, one per line.
    pub reboot_packages: PathBuf,
}

impl Paths {
    /// Where Ubuntu's update-notifier-common puts them.
    #[must_use]
    pub fn system() -> Self {
        Self {
            updates_available: PathBuf::from("/var/lib/update-notifier/updates-available"),
            apt_check: PathBuf::from("/usr/lib/update-notifier/apt-check"),
            apt: PathBuf::from("apt"),
            reboot_required: PathBuf::from("/var/run/reboot-required"),
            reboot_packages: PathBuf::from("/var/run/reboot-required.pkgs"),
        }
    }
}

/// Reboot Status, in the warning colour when a reboot is needed: with
/// the flag file there, `Reboot required (package: P)` for one package in
/// `.pkgs`, `Reboot required (N packages)` for several, and `Reboot
/// required` when the list is empty or can't be read; without it nothing,
/// so the line is hidden. sb-go then ran update-notifier's
/// `update-motd-reboot-required`, whose seven lines on 22.04, 24.04 and
/// 26.04 print the flag file only when it exists (Difference 37): a
/// child that could only print nothing.
#[must_use]
pub fn reboot(paths: &Paths, paint: &Paint) -> Out {
    if paths.reboot_required.exists() {
        let (line, packages) = required(&paths.reboot_packages);
        let value = json!({ "required": true, "packages": packages, "text": line });
        return Out::value(paint.warning(&line), value);
    }
    Out::value(String::new(), json!({}))
}

/// The flag file's text and the packages from `.pkgs`, read with
/// cli-core's 1 MiB cap, each made safe to draw.
fn required(packages: &Path) -> (String, Vec<String>) {
    let text = match sb_cli_core::config::read_small(packages) {
        Ok(text) => text.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(file = %packages.display(), "reboot packages not read: {err}");
            String::new()
        }
    };
    let names: Vec<String> = text
        .split('\n')
        .filter(|name| !name.is_empty())
        .map(|name| one_line(name.as_bytes()))
        .collect();
    let line = match names.as_slice() {
        [] => "Reboot required".to_string(),
        [one] => format!("Reboot required (package: {one})"),
        many => format!("Reboot required ({} packages)", many.len()),
    };
    (line, names)
}

/// The child's stdout, trimmed and made safe to draw, or empty when it
/// can't start, fails or runs past [`CHILD_TIMEOUT`] (sb-go's `Not
/// available`, which every caller treats as no answer). It runs through
/// sb-exec, in its own process group, ended at the timeout; `what` names
/// it in the run log.
pub(crate) async fn child_output(cmd: Cmd, what: &str) -> String {
    let ran = cmd
        .timeout(CHILD_TIMEOUT)
        .capture(&CancellationToken::new())
        .await;
    match ran {
        Ok(captured) if captured.outcome.ending == Ending::Exited(0) => {
            block(captured.stdout.as_bytes())
        }
        Ok(captured) => {
            tracing::warn!(child = what, ending = %captured.outcome.ending, "motd child failed");
            String::new()
        }
        Err(err) => {
            tracing::warn!(child = what, "motd child not run: {err}");
            String::new()
        }
    }
}

/// sb-go's last answer when no source says anything.
const UNKNOWN: &str = "Update status unknown";

/// Package Status, and its `--json` value `{updates, text}` (motd spec,
/// `--json`): the line's first number, 0 for `System is up to date`, `null`
/// when the status is unknown. Read from the line, which is plain in a
/// `--json` run.
pub async fn packages_out(paths: &Paths, paint: &Paint) -> Out {
    let line = packages(paths, paint).await;
    let updates = if line == UNKNOWN {
        None
    } else if line == "System is up to date" {
        Some(0)
    } else {
        first_number(&line)
    };
    let value = json!({ "updates": updates, "text": line });
    Out::value(line, value)
}

/// The first run of ASCII digits in `line`, as a number.
fn first_number(line: &str) -> Option<u64> {
    let start = line.find(|c: char| c.is_ascii_digit())?;
    let digits: String = line[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Package Status: the first source that answers, as sb-go asks them.
pub async fn packages(paths: &Paths, paint: &Paint) -> String {
    if let Some(line) = from_summary(&paths.updates_available, paint) {
        return line;
    }
    let checked = child_output(
        Cmd::new(paths.apt_check.as_os_str())
            .arg("--human-readable")
            .arg("--no-esm-messages"),
        "apt-check",
    )
    .await;
    if let Some(line) = from_apt_check(&checked, paint) {
        return line;
    }
    let listed = child_output(
        Cmd::new(paths.apt.as_os_str())
            .arg("list")
            .arg("--upgradable"),
        "apt list",
    )
    .await;
    from_apt_list(&listed, paint).unwrap_or_else(|| UNKNOWN.to_string())
}

/// Whether a line speaks of ESM, which sb-go never shows.
fn esm(line: &str) -> bool {
    line.contains("ESM") || line.contains("esm")
}

/// `line` with its numbers in the value colour, as sb-go's
/// `re.ReplaceAllString(line, ValueStyle.Render(first))` writes it: every
/// run of digits becomes the line's first number. update-notifier's
/// lines carry one number (`apt_check.py`'s `%i updates can be applied
/// immediately.`), where that is the same as colouring each. Go's `\d`
/// is ASCII only, hence `[0-9]`.
///
/// The runs found by hand, as regex's `[0-9]+` finds them (a test compares
/// them): why not regex, its compile and the CPU line's pattern's were
/// 1.2 M instructions at each login (`system::core_tail`).
fn coloured(line: &str, paint: &Paint) -> String {
    let mut runs = digit_runs(line).peekable();
    let Some(first) = runs.peek() else {
        return line.to_string();
    };
    let number = paint.value(&line[first.clone()]);
    let mut out = String::with_capacity(line.len() + number.len());
    let mut last = 0;
    for run in runs {
        out.push_str(&line[last..run.start]);
        out.push_str(&number);
        last = run.end;
    }
    out.push_str(&line[last..]);
    out
}

/// Each run of ASCII digits in `line`, from the left.
fn digit_runs(line: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let bytes = line.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at + bytes[at..].iter().position(u8::is_ascii_digit)?;
        let end = bytes[start..]
            .iter()
            .position(|b| !b.is_ascii_digit())
            .map_or(bytes.len(), |len| start + len);
        at = end;
        Some(start..end)
    })
}

/// The `updates-available` file's answer: its first line that says
/// updates `can be applied immediately` and isn't about ESM, cut after
/// its first full stop, or `System is up to date` when a line says so;
/// none when the file is missing, empty, unreadable or says neither.
fn from_summary(path: &Path, paint: &Paint) -> Option<String> {
    let text = match sb_cli_core::config::read_small(path) {
        Ok(text) => text?,
        Err(err) => {
            tracing::warn!(file = %path.display(), "update summary not read: {err}");
            return None;
        }
    };
    if text.is_empty() {
        return None;
    }
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| one_line(line.as_bytes()))
        .collect();
    if let Some(line) = lines
        .iter()
        .find(|line| line.contains("can be applied immediately") && !esm(line))
    {
        let cut = line.find('.').map_or(line.as_str(), |stop| &line[..=stop]);
        return Some(coloured(cut, paint));
    }
    lines
        .iter()
        .any(|line| line.contains("up to date") || line.contains("Up to date"))
        .then(|| "System is up to date".to_string())
}

/// apt-check's answer: its `packages can be updated` line, or else its
/// first line about an update or a package; none for ESM lines or no
/// output.
fn from_apt_check(output: &str, paint: &Paint) -> Option<String> {
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    lines
        .iter()
        .find(|line| line.contains("packages can be updated") && !esm(line))
        .or_else(|| {
            lines.iter().find(|line| {
                !line.is_empty()
                    && !esm(line)
                    && (line.contains("update") || line.contains("package"))
            })
        })
        .map(|line| coloured(line, paint))
}

/// apt's answer: the lines naming a package (`name/suite ...`, not
/// `Listing...`) counted, when there are any.
fn from_apt_list(output: &str, paint: &Paint) -> Option<String> {
    let lines: Vec<&str> = output.split('\n').collect();
    if lines.len() < 2 {
        return None;
    }
    let count = lines
        .iter()
        .filter(|line| line.contains('/') && !line.contains("Listing"))
        .count();
    (count > 0).then(|| {
        format!(
            "{} updates can be applied immediately",
            paint.value(&count.to_string())
        )
    })
}

#[cfg(test)]
pub(crate) mod tests;
