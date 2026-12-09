//! Where a role's metadata is, and what it says (the announcement-conditions
//! spec, "Inputs", D23): read once per role per run, the first roles
//! directory that has the role winning, as in Ansible's role search, then
//! `roles_retired/<role>.yml` in the same repository order. A role sb
//! can't read is unknown, with one run-log record.

pub mod metadata;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use metadata::{Metadata, Place};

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
