//! validate-config's renamed and ignored variables in `localhost.yml`
//! (the announcement-conditions spec, "Renamed and ignored variables";
//! the config spec, decision 13): each top-level key that a role's
//! metadata names as an old name is an issue naming the new key; a
//! configured instance's `<instance>_paths_folder` of a `multi` role,
//! which Ansible ignores, is a warning. Matching is by exact name.
//!
//! The roles are those in Saltbox's `roles/` and, when the checkout is
//! there, Sandbox's (not `roles_retired/`). A role without a metadata
//! file adds nothing; one whose file sb can't read adds nothing, and
//! [`Roles::metadata`] records why in the run log.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::metadata::{Instances, Metadata, is_role_name};
use super::{Resolver, Roles, SALTBOX_DIRECTORIES, SANDBOX_DIRECTORIES};
use crate::issue::Issue;
use crate::parse::{Keyed, TopKey};

/// What a key of `localhost.yml` is to a role.
#[derive(Debug)]
enum Finding {
    /// An old name of `key`.
    Renamed { key: String, role: String },
    /// A configured instance's `<instance>_paths_folder`, as written or
    /// with `-` read as `_`; `location` is the key that moves it, in the
    /// same form.
    Ignored {
        instance: String,
        role: String,
        location: String,
    },
}

/// The issues and warnings, in the file's key order.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) issues: Vec<Issue>,
    pub(crate) warnings: Vec<String>,
}

/// A role whose metadata was read, and the roles it was found among.
type Read<'r> = (&'r Roles, String, Rc<Metadata>);

/// The findings for `localhost.yml` (`file`, relative to the Saltbox root
/// `root`), which `parse::check` has read and found nothing wrong with;
/// Sandbox's roles are at `sandbox_var` (`SB_SANDBOX_DIR`'s value) when set
/// and not empty, else under the inventory's appdata path. The file's
/// values (the resolver's instances) are read only when it sets a
/// `_paths_folder` key no old name covers. A key behind an alias or a merge
/// key (`<<`) isn't seen; Saltbox's inventory uses neither (cli-core's
/// `appdata_path`).
pub(crate) fn check(
    root: &Path,
    sandbox_var: Option<OsString>,
    file: &str,
    Keyed { prepared, keys }: &Keyed,
) -> Found {
    let saltbox = Roles::saltbox(root);
    let sandbox_root = sb_cli_core::config::sandbox_dir_or(sandbox_var, || {
        sb_cli_core::config::appdata_from_prepared(prepared)
    });
    let sandbox = Roles::sandbox(&sandbox_root, root);
    let mut declared: Vec<(&Roles, String, Option<PathBuf>)> =
        role_files(root, SALTBOX_DIRECTORIES)
            .into_iter()
            .map(|(role, file)| (&saltbox, role, file))
            .collect();
    if sandbox_root.is_dir() {
        declared.extend(
            role_files(&sandbox_root, SANDBOX_DIRECTORIES)
                .into_iter()
                .map(|(role, file)| (&sandbox, role, file)),
        );
    }
    let read: Vec<Read<'_>> = declared
        .into_iter()
        .filter_map(|(roles, role, file)| {
            let metadata = match file {
                Some(file) => roles.load_live(&role, &file),
                None => roles.metadata(&role),
            }
            .ok()?;
            Some((roles, role, metadata))
        })
        .collect();
    if read.is_empty() {
        return Found::default();
    }
    let mut findings = renamed(&read);
    if keys
        .iter()
        .any(|key| key.name.ends_with("_paths_folder") && !findings.contains_key(&key.name))
    {
        folders(&read, &Resolver::new(root), &mut findings);
    }
    reported(&findings, file, keys)
}

/// Each old name a role's `renamed_from` lists, the first role's winning.
fn renamed(read: &[Read<'_>]) -> HashMap<String, Finding> {
    let mut findings = HashMap::new();
    for (_, role, metadata) in read {
        for renamed in &metadata.renamed_from {
            for old in &renamed.old {
                findings
                    .entry(old.clone())
                    .or_insert_with(|| Finding::Renamed {
                        key: renamed.key.clone(),
                        role: role.clone(),
                    });
            }
        }
    }
    findings
}

/// The ignored `<instance>_paths_folder` keys of each `multi` role's
/// configured instances added to `findings` where no old name has them.
/// A role whose instances sb can't tell adds none, with a run-log record
/// (the resolver's reasons quote no value).
fn folders(read: &[Read<'_>], resolver: &Resolver, findings: &mut HashMap<String, Finding>) {
    for (roles, role, metadata) in read {
        if !matches!(metadata.instances, Instances::Multi(_)) {
            continue;
        }
        let instances = match resolver.instances(roles, role) {
            Ok(instances) => instances,
            Err(reason) => {
                tracing::info!(
                    role = role.as_str(),
                    reason = %reason,
                    "role instances unknown; its folder keys aren't checked"
                );
                continue;
            }
        };
        for instance in &instances {
            for form in forms(instance) {
                findings
                    .entry(format!("{form}_paths_folder"))
                    .or_insert_with(|| Finding::Ignored {
                        instance: instance.clone(),
                        role: role.clone(),
                        location: format!("{form}_paths_location"),
                    });
            }
        }
    }
}

/// `instance` as written, then with `-` read as `_` when it has one:
/// the two forms `role_var` looks an instance's keys up by, in its order.
fn forms(instance: &str) -> Vec<String> {
    let mut forms = vec![instance.to_string(), instance.replace('-', "_")];
    forms.dedup();
    forms
}

/// `keys` (the file's top-level keys) that `findings` has, as issues and
/// warnings, in the file's order.
fn reported(findings: &HashMap<String, Finding>, file: &str, keys: &[TopKey]) -> Found {
    let mut found = Found::default();
    for key in keys {
        let Some(finding) = findings.get(&key.name) else {
            continue;
        };
        let issue = |message: String| Issue {
            file: file.to_string(),
            line: key.line,
            column: key.column,
            path: key.name.clone(),
            message,
            kind: crate::issue::Kind::Rule,
        };
        match finding {
            Finding::Renamed { key: new, role } => found
                .issues
                .push(issue(format!("renamed to {new} (role {role})"))),
            Finding::Ignored {
                instance,
                role,
                location,
            } => found.warnings.push(
                issue(format!(
                    "Ansible ignores this key; use {location} to move the instance '{instance}' (role {role})"
                ))
                .to_string(),
            ),
        }
    }
    found
}

/// The role folders under `repository`'s roles `directories` (the
/// resolver's, so the two read the same roles) that have a metadata file,
/// sorted by name, each once. When the metadata file is in the first
/// directory (`directories[0]`), its path is kept so the caller can read it
/// directly without repeating the `stat` lookup; later directories return
/// `None` so `Roles::metadata` still enforces higher-precedence error
/// checks (for example a symlink loop in `roles/`).
fn role_files(repository: &Path, directories: &[&str]) -> BTreeMap<String, Option<PathBuf>> {
    let mut found = BTreeMap::new();
    for (dir_index, directory) in directories.iter().enumerate() {
        let directory = repository.join(directory);
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !is_role_name(&name) || found.contains_key(&name) {
                continue;
            }
            // Skip plain files directly from directory-entry metadata
            // (`d_type`) without issuing a `stat` for `meta/saltbox_role.yml`.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() && !kind.is_symlink() {
                continue;
            }
            let file = directory.join(&name).join("meta/saltbox_role.yml");
            if file.is_file() {
                found.insert(name, (dir_index == 0).then_some(file));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
