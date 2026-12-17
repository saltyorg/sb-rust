//! The role resolver (the announcement-conditions spec, "The role
//! resolver"): where a role's metadata is and what it says ([`Roles`]:
//! read once per role per run, the first file found winning, as in
//! Ansible's role search, then `roles_retired/<role>.yml` in the same
//! repository order, D23), and what `localhost.yml` and Saltbox's config
//! files make of it ([`Resolver`], behind the `all.yml` guard). Input sb can't read exactly
//! is unknown, with one run-log record.

pub mod inventory;
pub mod metadata;
pub(crate) mod outdated;
mod values;

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use inventory::{Gap, Inventory, Setting};
use metadata::{Instances, Metadata, Part, Paths, Place, Template};
use values::{Piece, Reference};

/// The roles a run can see: its repositories in lookup order, each with
/// the roles directories its Ansible reads.
#[derive(Debug)]
pub struct Roles {
    repositories: Vec<Repository>,
    read: RefCell<HashMap<String, Answer>>,
}

/// A role's metadata, or the reason it's unknown.
pub type Answer = Result<Rc<Metadata>, Rc<str>>;

/// Saltbox's roles directories, in its `ansible.cfg`'s `roles_path`
/// order; validate-config's renamed-variable check walks the same ones.
pub(crate) const SALTBOX_DIRECTORIES: &[&str] = &["roles", "resources/roles"];

/// Sandbox's own roles directories (Saltbox's follow them).
pub(crate) const SANDBOX_DIRECTORIES: &[&str] = &["roles"];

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
            directories: SALTBOX_DIRECTORIES,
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
                directories: SANDBOX_DIRECTORIES,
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

    /// Loads `role`'s live metadata directly from `file` (when the caller
    /// already verified `file` is in the highest-precedence roles directory)
    /// and caches the result identically to [`Self::metadata`].
    pub(crate) fn load_live(&self, role: &str, file: &Path) -> Answer {
        if let Some(answer) = self.read.borrow().get(role) {
            return answer.clone();
        }
        let answer = metadata::read(file, role, Place::Live)
            .map_err(|reason| format!("{}: {reason}", file.display()))
            .map(Rc::new)
            .map_err(|reason| {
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
        // Only check whether a role folder exists when no metadata file was
        // found, to tell a role without metadata from one that isn't there;
        // an unreadable folder counts as absent.
        let folder = self.repositories.iter().any(|repository| {
            repository
                .directories
                .iter()
                .any(|directory| repository.root.join(directory).join(role).is_dir())
        });
        if folder {
            Err(format!("role {role} has no role metadata"))
        } else {
            Err(format!("no roles directory has role {role}"))
        }
    }
}

/// The role resolver's inputs for a run (the announcement-conditions spec,
/// "The role resolver"): Saltbox's `all.yml` guard, `localhost.yml` and
/// Saltbox's config files, each read once, on the first answer that needs
/// it. A tripped guard, or an inventory or config file sb can't read, is
/// recorded in the run log then, once.
pub struct Resolver {
    saltbox: PathBuf,
    guard: OnceCell<Result<(), Rc<str>>>,
    inventory: OnceCell<Result<Inventory, Rc<str>>>,
    config: OnceCell<Result<HashMap<String, Setting>, Rc<str>>>,
}

impl fmt::Debug for Resolver {
    /// Its checkout only: the config files' values may be secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolver")
            .field("saltbox", &self.saltbox)
            .finish_non_exhaustive()
    }
}

/// `all.yml`'s lines the resolver was built for: Saltbox's defaults of
/// `server_root_path` and `server_appdata_path`, which make `/opt` the
/// appdata folder when the user sets neither.
const ALL_YML: [&str; 2] = [
    "server_root_path: \"/\"",
    "server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"",
];

/// Saltbox's config files, in the order its `saltbox_config` vars plugin
/// merges them, after `localhost.yml`, so their top-level names outrank
/// it: each the user's `<name>.yml` at the root, else the shipped
/// `defaults/<name>.yml.default`. The conformance corpus holds Saltbox to
/// this list and order (D14).
const CONFIG_FILES: [&str; 6] = [
    "accounts",
    "settings",
    "adv_settings",
    "backup_config",
    "providers",
    "hetzner_vlan",
];

/// Why a config file's value is unknown, without the value.
const CONFIG_VALUE: &str = "its value in Saltbox's config files isn't a string sb reads";

/// Why a config file's value can't be resolved, without the value.
const CONFIG_TEMPLATE: &str = "its value in Saltbox's config files isn't one sb can resolve";

/// What a reference finds: the setting, and whether a config file set it.
struct Found<'r> {
    setting: Cow<'r, Setting>,
    config: bool,
}

impl Resolver {
    /// The resolver for the Saltbox checkout at `saltbox`; nothing is
    /// read yet.
    #[must_use]
    pub fn new(saltbox: &Path) -> Self {
        Self {
            saltbox: saltbox.to_path_buf(),
            guard: OnceCell::new(),
            inventory: OnceCell::new(),
            config: OnceCell::new(),
        }
    }

    /// Role `role`'s configured instances, its metadata found in `roles`.
    ///
    /// # Errors
    ///
    /// The reason they're unknown: a tripped guard, an inventory, config
    /// file or metadata sb can't read, or a value it can't use.
    pub fn instances(&self, roles: &Roles, role: &str) -> Result<Vec<String>, Rc<str>> {
        self.inventory()?;
        let metadata = roles.metadata(role)?;
        match &metadata.instances {
            Instances::Multi(default) => {
                let key = format!("{role}_instances");
                match &*self.lookup(&Reference::bare(&key))?.setting {
                    Setting::Absent => Ok(default.clone()),
                    Setting::List(items) => items
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let at = format!("{key}[{index}]");
                            item.clone()
                                .map_err(|reason| unknown(&format!("`{at}`: {reason}")))
                                .and_then(|name| instance(name, &at))
                        })
                        .collect(),
                    Setting::Text(_) | Setting::Unsafe(_) => {
                        Err(unknown(&format!("`{key}` is a string, not a list")))
                    }
                    Setting::Mapping(_) => {
                        Err(unknown(&format!("`{key}` is a mapping, not a list")))
                    }
                    Setting::Null => Err(unknown(&format!("`{key}` is null"))),
                    Setting::Unknown(reason) => Err(unknown(&format!("`{key}`: {reason}"))),
                }
            }
            Instances::Single(default) => {
                let key = format!("{role}_name");
                match &*self.lookup(&Reference::bare(&key))?.setting {
                    Setting::Absent => Ok(vec![default.clone()]),
                    Setting::Text(name) => Ok(vec![instance(name.clone(), &key)?]),
                    Setting::Unsafe(name) => Ok(vec![docker_name(name.clone(), &key)?]),
                    Setting::List(_) => Err(unknown(&format!("`{key}` is a list, not a string"))),
                    Setting::Mapping(_) => {
                        Err(unknown(&format!("`{key}` is a mapping, not a string")))
                    }
                    Setting::Null => Err(unknown(&format!("`{key}` is null"))),
                    Setting::Unknown(reason) => Err(unknown(&format!("`{key}`: {reason}"))),
                }
            }
        }
    }

    /// `server_appdata_path`: the user's value, else Saltbox's default
    /// (`/opt`: the guard holds `all.yml` to it, and `server_root_path`
    /// isn't set), as a clean absolute path.
    ///
    /// # Errors
    ///
    /// The reason it's unknown: a tripped guard, an inventory or config
    /// file sb can't read, or a value it can't read exactly or that isn't
    /// a clean absolute path.
    pub fn appdata(&self) -> Result<PathBuf, Rc<str>> {
        let scope = Scope {
            resolver: self,
            role: None,
            instance: "",
        };
        let text = scope.var(
            &Reference::bare("server_appdata_path"),
            &mut Walk::default(),
        )?;
        absolute(&text).ok_or_else(|| {
            unknown(
                "`server_appdata_path` isn't an absolute path without `..` or control characters",
            )
        })
    }

    /// Instance `instance` of role `role`'s location (its
    /// `_paths_location`, the folder mounted as `/config`), as `role_var`
    /// finds it: the first non-null of `<instance>_paths_location` and its
    /// dash-to-underscore form, then `<role>_role_paths_location`, whose
    /// value is the user's when set (a null makes `role_var` fail) and
    /// else the metadata's `location` template, or for `shared_with: O`
    /// role `O`'s location for `O`'s single name. `instance` is one of
    /// [`Resolver::instances`]' names: `<role>_name` is bound to it.
    ///
    /// # Errors
    ///
    /// The reason it's unknown: a tripped guard, an inventory, config file
    /// or metadata sb can't read, a value it can't read exactly, a role
    /// without an appdata folder, or a location that isn't a clean
    /// absolute path (none of the value is quoted).
    pub fn location(&self, roles: &Roles, role: &str, instance: &str) -> Result<PathBuf, Rc<str>> {
        let scope = Scope {
            resolver: self,
            role: Some((roles, role)),
            instance,
        };
        let text = scope.location(roles, role)?;
        absolute(&text).ok_or_else(|| {
            unknown("the location isn't an absolute path without `..` or control characters")
        })
    }

    /// What `reference` finds: its variable as Saltbox's config files set
    /// it, else as the inventory does (Ansible's precedence; a config
    /// file's top-level key replaces a whole mapping, `hash_behaviour`
    /// being `replace`), then each key into its mappings. A config file's
    /// value may be a secret, so the reason sb can't read one doesn't
    /// quote it.
    fn lookup(&self, reference: &Reference<'_>) -> Result<Found<'_>, Rc<str>> {
        let inventory = self.inventory()?;
        let config = self
            .config
            .get_or_init(|| {
                config(&self.saltbox).map_err(|reason| {
                    tracing::warn!(reason = %reason, "config files unknown to the role resolver");
                    unknown(&reason)
                })
            })
            .as_ref()
            .map_err(Rc::clone)?;
        let (top, from_config) = match config.get(reference.name) {
            Some(setting) => (Ok(Some(setting)), true),
            None => (inventory.entry(reference.name), false),
        };
        let found = |setting| Found {
            setting,
            config: from_config,
        };
        let mut current = match top {
            Ok(Some(setting)) => setting,
            Ok(None) => return Ok(found(Cow::Owned(Setting::Absent))),
            Err(gap) => {
                return Ok(found(Cow::Owned(Setting::Unknown(
                    gap.reason().to_string(),
                ))));
            }
        };
        for (index, key) in reference.keys.iter().enumerate() {
            current = match current {
                Setting::Mapping(fields) => match fields.entry(key) {
                    Ok(Some(next)) => next,
                    Ok(None) => return Ok(found(Cow::Owned(Setting::Absent))),
                    Err(gap) => {
                        return Ok(found(Cow::Owned(Setting::Unknown(
                            gap.reason().to_string(),
                        ))));
                    }
                },
                Setting::Unknown(_) => break,
                _ => {
                    let outer = Reference {
                        name: reference.name,
                        keys: reference.keys[..index].to_vec(),
                    };
                    return Err(unknown(&format!("`{outer}` isn't a mapping")));
                }
            };
        }
        Ok(found(match current {
            Setting::Unknown(_) if from_config => {
                Cow::Owned(Setting::Unknown(CONFIG_VALUE.to_string()))
            }
            Setting::List(items) if from_config => Cow::Owned(Setting::List(
                items
                    .iter()
                    .map(|item| item.clone().map_err(|_| CONFIG_VALUE.to_string()))
                    .collect(),
            )),
            setting => Cow::Borrowed(setting),
        }))
    }

    /// Whether `localhost.yml` sets `key` at its top level, whatever the
    /// value.
    ///
    /// The announcement-conditions spec's `variable` (D37): the inventory
    /// as the resolver reads it, once per run, but without the `all.yml`
    /// guard, which concerns only the appdata path. A key the file
    /// doesn't name is unset, unless a merge key or a key sb can't read
    /// may set it.
    ///
    /// # Errors
    ///
    /// The reason it's unknown: the inventory can't be read exactly, or
    /// what may set the key.
    pub fn sets(&self, key: &str) -> Result<bool, Rc<str>> {
        match self.inventory_file()?.entry(key) {
            Ok(found) => Ok(found.is_some()),
            Err(gap) => Err(Rc::from(gap.reason())),
        }
    }

    /// The inventory, behind the guard.
    fn inventory(&self) -> Result<&Inventory, Rc<str>> {
        self.guard
            .get_or_init(|| {
                guard(&self.saltbox).map_err(|reason| {
                    tracing::warn!(reason = %reason, "role resolver guard tripped");
                    unknown(&reason)
                })
            })
            .clone()?;
        self.inventory_file()
    }

    /// The inventory, read once per run.
    fn inventory_file(&self) -> Result<&Inventory, Rc<str>> {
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

/// What Saltbox's config files set, merged as its `saltbox_config` plugin
/// merges them: each file picked as `_config_file` picks it (a path that
/// isn't a file is passed over, as `os.path.isfile` passes it), read as
/// cli-core reads Saltbox's config files (at most 1 MiB), a later file's
/// top-level key replacing an earlier one's.
fn config(saltbox: &Path) -> Result<HashMap<String, Setting>, String> {
    let mut merged = HashMap::new();
    for name in CONFIG_FILES {
        let candidates = [
            (format!("{name}.yml"), saltbox.join(format!("{name}.yml"))),
            (
                format!("{name}.yml.default"),
                saltbox.join("defaults").join(format!("{name}.yml.default")),
            ),
        ];
        let Some((file, path)) = candidates
            .into_iter()
            .find(|(_, path)| std::fs::metadata(path).is_ok_and(|found| found.is_file()))
        else {
            continue;
        };
        let text = match sb_cli_core::config::read_small(&path) {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(err) => return Err(format!("Saltbox's config file {file} can't be read: {err}")),
        };
        let found = Inventory::parse_file(&file, &text)
            .map_err(|reason| format!("Saltbox's config file {file} {reason}"))?;
        match found.gap() {
            Some(Gap::Merge) => {
                return Err(format!("Saltbox's config file {file} uses a merge key"));
            }
            Some(Gap::Key) => {
                return Err(format!(
                    "Saltbox's config file {file} has a key sb can't read"
                ));
            }
            None => {}
        }
        merged.extend(found.into_settings());
    }
    Ok(merged)
}

/// How deep a user's value may nest references to other values (the
/// spec's "Rules", Limits).
pub(crate) const MAX_NESTING: usize = 32;
/// How many references one answer may follow in all (the spec's
/// "Rules", Limits): a value doubling at each level stops here.
pub(crate) const MAX_STEPS: usize = 1_000;
/// The longest value an answer may build or read, in bytes (a path's
/// limit).
pub(crate) const MAX_VALUE: usize = 4096;

/// One answer's evaluation: the references being evaluated, innermost
/// last (a cycle repeats one), and the references followed so far.
#[derive(Default)]
struct Walk {
    stack: Vec<String>,
    steps: usize,
}

/// Where a user's value is evaluated: the role (with where its metadata
/// is) and the instance `<role>_name` is bound to (the instance loop's
/// task var), if any.
struct Scope<'r> {
    resolver: &'r Resolver,
    role: Option<(&'r Roles, &'r str)>,
    instance: &'r str,
}

impl Scope<'_> {
    /// Role `role`'s location for the scope's instance, before the
    /// absolute-path check.
    fn location(&self, roles: &Roles, role: &str) -> Result<String, Rc<str>> {
        let mut keys = vec![format!("{}_paths_location", self.instance)];
        if self.instance.contains('-') {
            keys.push(keys[0].replace('-', "_"));
        }
        for key in keys {
            let found = self.resolver.lookup(&Reference::bare(&key))?;
            match &*found.setting {
                Setting::Absent | Setting::Null => {}
                setting => {
                    return self.setting(&key, setting, found.config, &mut Walk::default());
                }
            }
        }
        let key = format!("{role}_role_paths_location");
        let found = self.resolver.lookup(&Reference::bare(&key))?;
        match &*found.setting {
            Setting::Absent => {}
            setting => return self.setting(&key, setting, found.config, &mut Walk::default()),
        }
        match &roles.metadata(role)?.paths {
            None => Err(unknown(&format!("role {role} has no appdata folder"))),
            Some(Paths::Own { location, .. }) => {
                self.template(role, location, &mut Walk::default())
            }
            Some(Paths::SharedWith(owner)) => {
                let theirs = roles.metadata(owner)?;
                if !matches!(theirs.instances, Instances::Single(_)) {
                    return Err(unknown(&format!(
                        "`shared_with` role {owner} isn't a single role"
                    )));
                }
                if !matches!(theirs.paths, Some(Paths::Own { .. })) {
                    return Err(unknown(&format!(
                        "`shared_with` role {owner} shares another role's folder"
                    )));
                }
                let names = self.resolver.instances(roles, owner)?;
                let name = names.first().map_or("", String::as_str);
                let scope = Scope {
                    resolver: self.resolver,
                    role: Some((roles, owner)),
                    instance: name,
                };
                scope.location(roles, owner)
            }
        }
    }

    /// Role `role`'s metadata template, its placeholders filled as schema
    /// 1's placeholder table has them.
    fn template(
        &self,
        role: &str,
        template: &Template,
        walk: &mut Walk,
    ) -> Result<String, Rc<str>> {
        let mut text = String::new();
        for part in template.parts() {
            match part {
                Part::Text(literal) => text.push_str(literal),
                Part::Appdata => {
                    text.push_str(&self.var(&Reference::bare("server_appdata_path"), walk)?);
                }
                Part::Name => text.push_str(self.instance),
                Part::Folder => {
                    let folder = format!("{role}_role_paths_folder");
                    text.push_str(&self.var(&Reference::bare(&folder), walk)?);
                }
            }
        }
        capped(&text)?;
        Ok(text)
    }

    /// What `reference` evaluates to: the instance for `<role>_name`; else
    /// what Saltbox's config files or the inventory set, evaluated; else,
    /// for `server_appdata_path` and `<role>_role_paths_folder`, Saltbox's
    /// default and the metadata's.
    fn var(&self, reference: &Reference<'_>, walk: &mut Walk) -> Result<String, Rc<str>> {
        let label = reference.to_string();
        if walk.stack.contains(&label) {
            return Err(unknown(&format!("`{label}` refers to itself")));
        }
        if walk.stack.len() >= MAX_NESTING {
            return Err(unknown(&format!(
                "references nest deeper than {MAX_NESTING}"
            )));
        }
        walk.steps += 1;
        if walk.steps > MAX_STEPS {
            return Err(unknown(&format!(
                "a value takes more than {MAX_STEPS} references"
            )));
        }
        let bare = reference.keys.is_empty();
        if let Some((_, role)) = self.role
            && bare
            && reference.name.strip_prefix(role) == Some("_name")
        {
            return Ok(self.instance.to_string());
        }
        let found = self.resolver.lookup(reference)?;
        walk.stack.push(label.clone());
        let value = match &*found.setting {
            Setting::Absent if bare && reference.name == "server_appdata_path" => {
                self.default_appdata()
            }
            Setting::Absent => match self.role {
                Some((roles, role))
                    if bare && reference.name.strip_prefix(role) == Some("_role_paths_folder") =>
                {
                    self.default_folder(roles, role, walk)
                }
                _ => Err(unknown(&format!(
                    "`{label}` isn't set in localhost.yml or Saltbox's config files"
                ))),
            },
            setting => self.setting(&label, setting, found.config, walk),
        };
        walk.stack.pop();
        value
    }

    /// `server_appdata_path`'s default, `/opt`, unless the user's
    /// `server_root_path` moves it (`all.yml` derives one from the other).
    fn default_appdata(&self) -> Result<String, Rc<str>> {
        match &*self
            .resolver
            .lookup(&Reference::bare("server_root_path"))?
            .setting
        {
            Setting::Absent => Ok("/opt".to_string()),
            _ => Err(unknown(
                "`server_root_path` is set, which moves `server_appdata_path`'s default",
            )),
        }
    }

    /// The metadata's folder for role `role` and the scope's instance.
    fn default_folder(
        &self,
        roles: &Roles,
        role: &str,
        walk: &mut Walk,
    ) -> Result<String, Rc<str>> {
        match &roles.metadata(role)?.paths {
            Some(Paths::Own { folder, .. }) => self.template(role, folder, walk),
            Some(Paths::SharedWith(_)) => {
                Err(unknown(&format!("role {role}'s folder is another role's")))
            }
            None => Err(unknown(&format!("role {role} has no appdata folder"))),
        }
    }

    /// `setting` of `key` as a string: its text evaluated, or `!unsafe`
    /// text as written. A config file's text that can't be evaluated is
    /// unknown without quoting it (`config`).
    fn setting(
        &self,
        key: &str,
        setting: &Setting,
        config: bool,
        walk: &mut Walk,
    ) -> Result<String, Rc<str>> {
        match setting {
            Setting::Text(text) => {
                let value = self.evaluate(key, text, walk);
                if config {
                    value.map_err(|_| unknown(&format!("`{key}`: {CONFIG_TEMPLATE}")))
                } else {
                    value
                }
            }
            Setting::Unsafe(text) => Ok(text.clone()),
            Setting::Absent => Err(unknown(&format!(
                "`{key}` isn't set in localhost.yml or Saltbox's config files"
            ))),
            Setting::Null => Err(unknown(&format!("`{key}` is null"))),
            Setting::List(_) => Err(unknown(&format!("`{key}` is a list"))),
            Setting::Mapping(_) => Err(unknown(&format!("`{key}` is a mapping"))),
            Setting::Unknown(reason) => Err(unknown(&format!("`{key}`: {reason}"))),
        }
    }

    /// The text `text` of `key`, its references evaluated.
    fn evaluate(&self, key: &str, text: &str, walk: &mut Walk) -> Result<String, Rc<str>> {
        let pieces =
            values::pieces(text).map_err(|reason| unknown(&format!("`{key}`: {reason}")))?;
        let mut value = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(literal) => value.push_str(literal),
                Piece::Var(reference) => value.push_str(&self.var(&reference, walk)?),
            }
            capped(&value)?;
        }
        Ok(value)
    }
}

/// Refuses a value past [`MAX_VALUE`].
fn capped(value: &str) -> Result<(), Rc<str>> {
    if value.len() > MAX_VALUE {
        return Err(unknown(&format!(
            "a value is longer than {MAX_VALUE} bytes"
        )));
    }
    Ok(())
}

/// `text` as an absolute path, cleaned as cli-core cleans appdata
/// (`Path::components`), or none when it isn't absolute, has a `..` (which
/// could leave the folder Ansible meant) or a character a terminal or log
/// would show other than as written: one [`crate::issue::escape_controls`]
/// escapes (control characters, NUL among them, and invisible or
/// direction marks).
fn absolute(text: &str) -> Option<PathBuf> {
    let path = Path::new(text);
    let clean = path.is_absolute()
        && crate::issue::escape_controls(text) == text
        && path
            .components()
            .all(|component| component != Component::ParentDir);
    clean.then(|| path.components().collect())
}

/// A reason, as answers carry it.
fn unknown(reason: &str) -> Rc<str> {
    Rc::from(reason)
}

/// `name`, an instance name from the inventory at `at`, when sb can use it
/// as written: not empty, no template (whose value sb doesn't know), and a
/// container name Docker accepts, as Saltbox names each instance's
/// container after it (moby's `RestrictedNamePattern`,
/// `^[a-zA-Z0-9][a-zA-Z0-9_.-]+$`,
/// <https://github.com/moby/moby/blob/master/daemon/names/names.go>), so
/// no `/` or `..` can reach a path.
fn instance(name: String, at: &str) -> Result<String, Rc<str>> {
    if name.is_empty() {
        return Err(unknown(&format!("`{at}` is empty")));
    }
    if ["{{", "{%", "{#"].iter().any(|open| name.contains(open)) {
        return Err(unknown(&format!("`{at}` is a template")));
    }
    docker_name(name, at)
}

/// `name`, from the inventory at `at`, when Docker accepts it as a
/// container name ([`is_docker_name`]).
fn docker_name(name: String, at: &str) -> Result<String, Rc<str>> {
    if name.is_empty() {
        return Err(unknown(&format!("`{at}` is empty")));
    }
    if !is_docker_name(&name) {
        return Err(unknown(&format!("`{at}` isn't a name Docker accepts")));
    }
    Ok(name)
}

/// Whether Docker accepts `name` as a container name,
/// `^[A-Za-z0-9][A-Za-z0-9_.-]+$`, two characters at least
/// (`RestrictedNamePattern`,
/// <https://github.com/moby/moby/blob/master/daemon/names/names.go>):
/// the instance names users set and the role metadata's own. Matched by
/// hand, as the capability map's "Fixed patterns matched by hand" says,
/// and tested against regex's own match.
pub(crate) fn is_docker_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() > 1
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The `all.yml` guard, on the Saltbox checkout at `saltbox`: each of
/// [`ALL_YML`]'s keys is on one line of `all.yml`, as written there.
fn guard(saltbox: &Path) -> Result<(), String> {
    let path = saltbox.join("inventories/group_vars/all.yml");
    let text = match sb_cli_core::config::read_small(&path) {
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
