//! The role resolver (the announcement-conditions spec, "The role
//! resolver"): where a role's metadata is and what it says ([`Roles`]:
//! read once per role per run, the first file found winning, as in
//! Ansible's role search, then `roles_retired/<role>.yml` in the same
//! repository order, D23), and what `localhost.yml` makes of it
//! ([`Resolver`], behind the `all.yml` guard). Input sb can't read exactly
//! is unknown, with one run-log record.

pub mod inventory;
pub mod metadata;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use inventory::{Inventory, Setting};
use metadata::{Instances, Metadata, Place};

/// The roles a run can see: its repositories in lookup order, each with
/// the roles directories its Ansible reads.
#[derive(Debug)]
pub struct Roles {
    repositories: Vec<Repository>,
    read: RefCell<HashMap<String, Answer>>,
}

/// A role's metadata, or the reason it's unknown.
pub type Answer = Result<Rc<Metadata>, Rc<str>>;

#[derive(Debug)]
struct Repository {
    root: PathBuf,
    /// Relative to `root`, in Ansible's `roles_path` order.
    directories: &'static [&'static str],
}

impl Roles {
    /// A Saltbox run's roles: Saltbox's `roles/` and `resources/roles/`
    /// (its `ansible.cfg`'s `roles_path`).
    #[must_use]
    pub fn saltbox(saltbox: &Path) -> Self {
        Self::new(vec![Repository {
            root: saltbox.to_path_buf(),
            directories: &["roles", "resources/roles"],
        }])
    }

    /// A Sandbox run's roles: Sandbox's `roles/`, then Saltbox's (Sandbox's
    /// `ansible.cfg`'s `roles_path`).
    #[must_use]
    pub fn sandbox(sandbox: &Path, saltbox: &Path) -> Self {
        let mut roles = Self::saltbox(saltbox);
        roles.repositories.insert(
            0,
            Repository {
                root: sandbox.to_path_buf(),
                directories: &["roles"],
            },
        );
        roles
    }

    fn new(repositories: Vec<Repository>) -> Self {
        Self {
            repositories,
            read: RefCell::new(HashMap::new()),
        }
    }

    /// `role`'s metadata, read on the first ask; an unknown role's reason
    /// is recorded in the run log then, once.
    ///
    /// # Errors
    ///
    /// The reason sb can't read the role: no roles directory or retired
    /// file has it, it isn't a role name, or its file is missing, can't be
    /// read or is outside schema 1.
    pub fn metadata(&self, role: &str) -> Answer {
        if let Some(answer) = self.read.borrow().get(role) {
            return answer.clone();
        }
        let answer = self.find(role).map(Rc::new).map_err(|reason| {
            tracing::warn!(role, reason = %reason, "role metadata unknown");
            Rc::from(reason)
        });
        self.read
            .borrow_mut()
            .insert(role.to_string(), answer.clone());
        answer
    }

    /// The first file that has `role`, read.
    fn find(&self, role: &str) -> Result<Metadata, String> {
        // A role name is a path component, so nothing else reaches a path.
        if !metadata::is_role_name(role) {
            return Err(format!("`{role}` isn't a role name"));
        }
        for repository in &self.repositories {
            for directory in repository.directories {
                // The first file found wins, as Saltbox's
                // `saltbox_role_defaults` plugin finds it: a role folder
                // without one is passed over.
                let file = repository
                    .root
                    .join(directory)
                    .join(role)
                    .join("meta")
                    .join("saltbox_role.yml");
                if present(&file)? {
                    return metadata::read(&file, role, Place::Live)
                        .map_err(|reason| format!("{}: {reason}", file.display()));
                }
            }
        }
        for repository in &self.repositories {
            let file = repository
                .root
                .join("roles_retired")
                .join(format!("{role}.yml"));
            if present(&file)? {
                return metadata::read(&file, role, Place::Retired)
                    .map_err(|reason| format!("{}: {reason}", file.display()));
            }
        }
        Err(format!("no roles directory has role {role}"))
    }
}

/// The role resolver's inputs for a run (the announcement-conditions spec,
/// "The role resolver"): Saltbox's `all.yml` guard and `localhost.yml`,
/// each read once, on the first answer that needs it. A tripped guard or
/// an inventory sb can't read is recorded in the run log then, once.
#[derive(Debug)]
pub struct Resolver {
    saltbox: PathBuf,
    guard: OnceCell<Result<(), Rc<str>>>,
    inventory: OnceCell<Result<Inventory, Rc<str>>>,
}

/// `all.yml`'s lines the resolver was built for: Saltbox's defaults of
/// `server_root_path` and `server_appdata_path`, which make `/opt` the
/// appdata folder when `localhost.yml` doesn't set one.
const ALL_YML: [&str; 2] = [
    "server_root_path: \"/\"",
    "server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"",
];

impl Resolver {
    /// The resolver for the Saltbox checkout at `saltbox`; nothing is
    /// read yet.
    #[must_use]
    pub fn new(saltbox: &Path) -> Self {
        Self {
            saltbox: saltbox.to_path_buf(),
            guard: OnceCell::new(),
            inventory: OnceCell::new(),
        }
    }

    /// Role `role`'s configured instances, its metadata found in `roles`.
    ///
    /// # Errors
    ///
    /// The reason they're unknown: a tripped guard, an inventory or
    /// metadata sb can't read, or a value of the inventory's it can't use.
    pub fn instances(&self, roles: &Roles, role: &str) -> Result<Vec<String>, Rc<str>> {
        let inventory = self.inventory()?;
        let metadata = roles.metadata(role)?;
        match &metadata.instances {
            Instances::Multi(default) => {
                let key = format!("{role}_instances");
                match inventory.get(&key) {
                    Setting::Absent => Ok(default.clone()),
                    Setting::List(items) => items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let at = format!("{key}[{index}]");
                            item.map_err(|reason| unknown(&format!("`{at}`: {reason}")))
                                .and_then(|name| instance(name, &at))
                        })
                        .collect(),
                    Setting::Text(_) => Err(unknown(&format!("`{key}` is a string, not a list"))),
                    Setting::Unknown(reason) => Err(unknown(&format!("`{key}`: {reason}"))),
                }
            }
            Instances::Single(default) => {
                let key = format!("{role}_name");
                match inventory.get(&key) {
                    Setting::Absent => Ok(vec![default.clone()]),
                    Setting::Text(name) => Ok(vec![instance(name, &key)?]),
                    Setting::List(_) => Err(unknown(&format!("`{key}` is a list, not a string"))),
                    Setting::Unknown(reason) => Err(unknown(&format!("`{key}`: {reason}"))),
                }
            }
        }
    }

    /// The inventory, behind the guard.
    fn inventory(&self) -> Result<&Inventory, Rc<str>> {
        self.guard
            .get_or_init(|| {
                guard(&self.saltbox.join("inventories/group_vars/all.yml")).map_err(|reason| {
                    tracing::warn!(reason = %reason, "role resolver guard tripped");
                    unknown(&reason)
                })
            })
            .clone()?;
        self.inventory
            .get_or_init(|| {
                Inventory::read(&sb_cli_core::config::inventory_path(&self.saltbox)).map_err(
                    |reason| {
                        tracing::warn!(reason = %reason, "inventory unknown to the role resolver");
                        unknown(&reason)
                    },
                )
            })
            .as_ref()
            .map_err(Rc::clone)
    }
}

/// A reason, as answers carry it.
fn unknown(reason: &str) -> Rc<str> {
    Rc::from(reason)
}

/// `name`, an instance name from the inventory at `at`, when sb can use it
/// as written: not empty, and no template (whose value sb doesn't know).
fn instance(name: String, at: &str) -> Result<String, Rc<str>> {
    if name.is_empty() {
        return Err(unknown(&format!("`{at}` is empty")));
    }
    if ["{{", "{%", "{#"].iter().any(|open| name.contains(open)) {
        return Err(unknown(&format!("`{at}` is a template")));
    }
    Ok(name)
}

/// The `all.yml` guard: each of [`ALL_YML`]'s keys is on one line of the
/// file at `path`, as written there.
fn guard(path: &Path) -> Result<(), String> {
    let text = match sb_cli_core::config::read_small(path) {
        Ok(Some(text)) => text,
        Ok(None) => return Err("all.yml isn't there".to_string()),
        Err(err) => return Err(format!("all.yml can't be read: {err}")),
    };
    for expected in ALL_YML {
        let key = expected.split_once(':').map_or(expected, |(key, _)| key);
        let mut lines = text
            .lines()
            .filter(|line| line.split_once(':').is_some_and(|(name, _)| name == key));
        if lines.next() != Some(expected) || lines.next().is_some() {
            return Err(format!(
                "all.yml's `{key}` line isn't the one sb was built for"
            ));
        }
    }
    Ok(())
}

/// Whether a file is at `path`, links followed as Ansible follows them.
/// Absent is not there; any other error is the reason the role is unknown.
fn present(path: &Path) -> Result<bool, String> {
    match std::fs::metadata(path) {
        Ok(found) => Ok(!found.is_dir()),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(err) => Err(format!("{} can't be read: {err}", path.display())),
    }
}

#[cfg(test)]
mod tests;
