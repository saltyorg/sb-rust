//! `sb announcements resolve` (hidden; the announcement-conditions spec,
//! "`sb announcements resolve` (hidden)", D18): the role resolver's
//! answers for named roles, as an entry of one repository's file sees
//! them, through the context the announcement gate decides with. For
//! Saltbox's and Sandbox's conformance corpus and sb's own CI.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_cli_core::exit;
use sb_cli_core::theme::Role;
use sb_term_ui::{Cell, Table};
use serde::Serialize;

use super::conditions::Context;
use crate::{Checkout, Checkouts};

/// What to resolve.
#[derive(Debug)]
pub struct Resolve<'a> {
    /// The Saltbox root (`localhost.yml` and the config files) and both
    /// checkouts.
    pub checkouts: &'a Checkouts,
    /// The roles, in the order given.
    pub roles: &'a [String],
    /// Whose roles they are (`--repo`).
    pub repo: Checkout,
}

/// The answers: `server_appdata_path`, then each role's (the spec's
/// JSON, keys in its order; fields are only ever added).
#[derive(Debug, Serialize)]
pub struct Answers {
    schema: u32,
    appdata: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    appdata_reason: Option<String>,
    roles: Vec<Answer>,
}

/// One role: its instances, or the reason they're unknown.
#[derive(Debug, Serialize)]
struct Answer {
    role: String,
    #[serde(flatten)]
    known: Known,
}

/// A role's instances (`"instances": […]`), or the reason they're
/// unknown (`"unknown": "…"`): serde's flattened externally tagged enum,
/// one key either way
/// (<https://serde.rs/attr-flatten.html>, <https://serde.rs/enum-representations.html>).
#[derive(Debug, Serialize)]
enum Known {
    #[serde(rename = "instances")]
    Instances(Vec<Instance>),
    #[serde(rename = "unknown")]
    Unknown(String),
}

/// One instance: its location, or `null` and the reason it's unknown.
#[derive(Debug, Serialize)]
struct Instance {
    name: String,
    location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// The answers for `request`.
///
/// # Errors
///
/// A fatal error, with nothing answered: the Saltbox checkout, or for
/// `--repo sandbox` the Sandbox one, isn't a directory.
pub fn resolve(request: &Resolve<'_>) -> anyhow::Result<Answers> {
    for checkout in [Checkout::Saltbox, request.repo] {
        let path = request.checkouts.path(checkout);
        if !path.is_dir() {
            anyhow::bail!(
                "the {} checkout isn't a directory: {}",
                checkout.name(),
                exit::escaped(&path.display().to_string())
            );
        }
    }
    let context = Context::new(request.checkouts);
    let (appdata, appdata_reason) = split(context.appdata_answer().as_ref().map(PathBuf::as_path));
    let roles = request
        .roles
        .iter()
        .map(|role| match context.resolved(request.repo, role) {
            Ok(instances) => Answer {
                role: role.clone(),
                known: Known::Instances(
                    instances
                        .iter()
                        .map(|(name, location)| {
                            let (location, reason) = split(location.as_ref().map(PathBuf::as_path));
                            Instance {
                                name: name.clone(),
                                location,
                                reason,
                            }
                        })
                        .collect(),
                ),
            },
            Err(reason) => Answer {
                role: role.clone(),
                known: Known::Unknown(reason.to_string()),
            },
        })
        .collect();
    Ok(Answers {
        schema: 1,
        appdata,
        appdata_reason,
        roles,
    })
}

/// A path as text, or `None` and the reason it's unknown.
fn split(answer: Result<&Path, &Rc<str>>) -> (Option<String>, Option<String>) {
    match answer {
        Ok(path) => (Some(path.display().to_string()), None),
        Err(reason) => (None, Some(reason.to_string())),
    }
}

impl Answers {
    /// The `--json` document: one line of compact JSON (cli-core's
    /// `json::line`, which escapes every control character).
    #[must_use]
    pub fn json(&self) -> String {
        sb_cli_core::json::line(self)
    }

    /// The `appdata` line above the table, escaped for a terminal.
    #[must_use]
    pub fn appdata_line(&self) -> String {
        match (&self.appdata, &self.appdata_reason) {
            (Some(path), _) => format!("appdata: {}", exit::escaped(path)),
            (None, reason) => format!(
                "appdata: unknown ({})",
                exit::escaped(reason.as_deref().unwrap_or_default())
            ),
        }
    }

    /// The answers as a table, a row per instance and one per role whose
    /// instances are unknown; every cell escaped for a terminal (a role
    /// name is the caller's text). Why not the table's own cleaning
    /// (term-ui's `DisplayText`): it drops an escape sequence, and the
    /// spec shows the caller's bytes, escaped.
    #[must_use]
    pub fn table(&self) -> Table {
        let mut table = Table::new(["Role", "Instance", "Location"]);
        let unknown = |reason: &str| {
            Cell::new(format!("unknown: {}", exit::escaped(reason))).role(Role::Warn)
        };
        for answer in &self.roles {
            let role = exit::escaped(&answer.role);
            match &answer.known {
                Known::Instances(instances) if instances.is_empty() => {
                    table.row([
                        Cell::new(role.clone()),
                        Cell::new("none").role(Role::Muted),
                        Cell::new(""),
                    ]);
                }
                Known::Instances(instances) => {
                    for instance in instances {
                        let location = match (&instance.location, &instance.reason) {
                            (Some(path), _) => Cell::new(exit::escaped(path)),
                            (None, reason) => unknown(reason.as_deref().unwrap_or_default()),
                        };
                        table.row([
                            Cell::new(role.clone()),
                            Cell::new(exit::escaped(&instance.name)),
                            location,
                        ]);
                    }
                }
                Known::Unknown(reason) => {
                    table.row([Cell::new(role.clone()), Cell::new(""), unknown(reason)]);
                }
            }
        }
        table
    }
}

#[cfg(test)]
mod tests;
