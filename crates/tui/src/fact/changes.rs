//! The staged changes (tui spec, editors, `sb fact`, Changes): what the
//! changes panel lists, keyed by names so they outlive a reload of the
//! catalog after a save, and their form as sb-config's `Change`s, which
//! the session checks before one is staged and saves.

use std::collections::BTreeMap;

use sb_config::facts::apply::Change;
use sb_config::facts::document::Edit;

/// What a staged change is on: an app, one of its copies, or a setting.
/// Its order is the page's: by app, then the app before its copies, a
/// copy before its settings, and by name within each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    App(String),
    Copy(String, String),
    Setting(String, String, String),
}

impl Ord for Target {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}

impl PartialOrd for Target {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Target {
    /// The app, then the copy (none for the app itself), then the key
    /// (none for a copy).
    fn order(&self) -> (&str, Option<&str>, Option<&str>) {
        match self {
            Self::App(role) => (role, None, None),
            Self::Copy(role, copy) => (role, Some(copy), None),
            Self::Setting(role, copy, key) => (role, Some(copy), Some(key)),
        }
    }

    /// The role (app) it is in.
    pub(super) fn role(&self) -> &str {
        match self {
            Self::App(role) | Self::Copy(role, _) | Self::Setting(role, ..) => role,
        }
    }

    /// Whether `self` is strictly inside `outer`: a copy or setting of a
    /// deleted app, a setting of a deleted copy.
    pub(super) fn inside(&self, outer: &Self) -> bool {
        match (self, outer) {
            (Self::Copy(role, _) | Self::Setting(role, ..), Self::App(app)) => role == app,
            (Self::Setting(role, copy, _), Self::Copy(app, app_copy)) => {
                role == app && copy == app_copy
            }
            _ => false,
        }
    }

    /// The app and copy above `self` that a deletion would cover.
    pub(super) fn outer(&self) -> Vec<Self> {
        match self {
            Self::App(_) => Vec::new(),
            Self::Copy(role, _) => vec![Self::App(role.clone())],
            Self::Setting(role, copy, _) => vec![
                Self::App(role.clone()),
                Self::Copy(role.clone(), copy.clone()),
            ],
        }
    }
}

/// A staged change. Its `Debug` leaves the value out (a fact can be a
/// secret).
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Pending {
    /// A setting's new value (or a new setting's).
    Set(String),
    /// Delete the app, the copy or the setting.
    Delete,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Set(_) => f.write_str("Set(..)"),
            Self::Delete => f.write_str("Delete"),
        }
    }
}

/// The staged changes, as sb-config's `Change`s: an app's deletion
/// unlinks its file, a copy's removes its section, a setting's its line;
/// a value is set, or added to its copy.
pub(super) fn to_changes(pending: &BTreeMap<Target, Pending>) -> Vec<Change> {
    pending
        .iter()
        .map(|(target, pending)| match (target, pending) {
            (Target::App(role), _) => Change::DeleteRole { role: role.clone() },
            (Target::Copy(role, copy), _) => Change::Edit {
                role: role.clone(),
                edit: Edit::DeleteInstance {
                    instance: copy.clone(),
                },
            },
            (Target::Setting(role, copy, key), Pending::Delete) => Change::Edit {
                role: role.clone(),
                edit: Edit::DeleteFact {
                    instance: copy.clone(),
                    key: key.clone(),
                },
            },
            (Target::Setting(role, copy, key), Pending::Set(value)) => Change::Edit {
                role: role.clone(),
                edit: Edit::Set {
                    instance: copy.clone(),
                    key: key.clone(),
                    value: value.clone(),
                },
            },
        })
        .collect()
}

/// A change's kind for the run log: never its value.
pub(super) fn kind(target: &Target, pending: &Pending, added: bool) -> &'static str {
    match (target, pending) {
        (Target::App(_), _) => "delete app",
        (Target::Copy(..), _) => "delete copy",
        (Target::Setting(..), Pending::Delete) => "delete setting",
        (Target::Setting(..), Pending::Set(_)) if added => "add setting",
        (Target::Setting(..), Pending::Set(_)) => "set setting",
    }
}

#[cfg(test)]
mod tests;
