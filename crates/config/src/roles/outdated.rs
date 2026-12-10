//! validate-config's renamed and ignored variables in `localhost.yml`
//! (the announcement-conditions spec, "Renamed and ignored variables";
//! the config spec, decision 13): each top-level key that a role's
//! metadata names as an old name is an issue naming the new key; a
//! configured instance's `<instance>_paths_folder` of a `multi` role,
//! which Ansible ignores, and a sidecar's `<parent>_<id>_paths_folder`
//! where it now moves the sidecar's data, are warnings (the sidecar's
//! through 1.0.x, D20). Matching is by exact name.
//!
//! The roles are those in Saltbox's `roles/` and, when the checkout is
//! there, Sandbox's (not `roles_retired/`). A role without a metadata
//! file adds nothing; one whose file sb can't read adds nothing, and
//! [`Roles::metadata`] records why in the run log.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use saphyr_parser::{Event, Parser};
use sb_cli_core::config::yaml::Prepared;

use super::metadata::{Instances, Metadata, Part, is_role_name};
use super::{Resolver, Roles};
use crate::issue::Issue;
use crate::scalar::{Value, resolve, short_tag};

/// A top-level key of the file: its name, its 1-based position as
/// written, and whether its value is null (YAML 1.1's empty, `~` or
/// `null`, as Ansible loads it; `role_var` skips such a key).
#[derive(Debug, PartialEq, Eq)]
struct Key {
    name: String,
    line: usize,
    column: usize,
    null: bool,
}

/// What a key of `localhost.yml` is to a role.
#[derive(Debug)]
enum Finding {
    /// An old name of `key`; with `instance`, its per-instance form.
    Renamed {
        key: String,
        role: String,
        instance: Option<String>,
    },
    /// A configured instance's `<instance>_paths_folder`, as written or
    /// with `-` read as `_`; `location` is the key that moves it, in the
    /// same form.
    Ignored {
        instance: String,
        role: String,
        location: String,
    },
    /// A sidecar's `<parent>_<id>_paths_folder` that now moves its data;
    /// `keep` is the location key that keeps it where it was.
    Sidecar {
        id: String,
        role: String,
        keep: String,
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
/// `root`), whose pre-pass is `prepared` and whose duplicate keys and
/// syntax were checked already. The file's keys are read only when some
/// role has metadata, and its values (the resolver's instances) only when
/// it sets a `_paths_folder` key no old name covers.
pub(crate) fn check(root: &Path, file: &str, prepared: &Prepared) -> Found {
    let saltbox = Roles::saltbox(root);
    let sandbox_root =
        sb_cli_core::config::appdata_path(&sb_cli_core::config::inventory_path(root))
            .join("sandbox");
    let sandbox = Roles::sandbox(&sandbox_root, root);
    let mut declared: Vec<(&Roles, String)> = role_names(root)
        .into_iter()
        .map(|role| (&saltbox, role))
        .collect();
    if sandbox_root.is_dir() {
        declared.extend(
            role_names(&sandbox_root)
                .into_iter()
                .map(|role| (&sandbox, role)),
        );
    }
    let read: Vec<Read<'_>> = declared
        .into_iter()
        .filter_map(|(roles, role)| {
            let metadata = roles.metadata(&role).ok()?;
            Some((roles, role, metadata))
        })
        .collect();
    if read.is_empty() {
        return Found::default();
    }
    let keys = top_level_keys(prepared);
    let mut findings = renamed(&read);
    if keys
        .iter()
        .any(|key| key.name.ends_with("_paths_folder") && !findings.contains_key(&key.name))
    {
        // A key set to null doesn't pin a path: `role_var` skips it.
        let set: HashSet<&str> = keys
            .iter()
            .filter(|key| !key.null)
            .map(|key| key.name.as_str())
            .collect();
        folders(&read, &Resolver::new(root), &set, &mut findings);
    }
    reported(&findings, file, &keys)
}

/// Each old name a role's `renamed_from` lists, the first role's winning.
fn renamed(read: &[Read<'_>]) -> HashMap<String, Finding> {
    let mut findings = HashMap::new();
    for (_, role, metadata) in read {
        for renamed in &metadata.renamed_from {
            for old in &renamed.old {
                findings
                    .entry(old.name.clone())
                    .or_insert_with(|| Finding::Renamed {
                        key: renamed.key.clone(),
                        role: role.clone(),
                        instance: old.instance.clone(),
                    });
            }
        }
    }
    findings
}

/// The folder keys of each role's configured instances added to
/// `findings` where no old name has them: sidecars' first, as a sidecar
/// key is the more specific (`<parent>_<id>_paths_folder` can also read
/// as an instance named `<parent>_<id>`), then `multi` roles' ignored
/// `<instance>_paths_folder`. A sidecar's key counts only where it now
/// moves the sidecar's data: its location is built from `{folder}`, and
/// `set` (the file's top-level keys) has no location key that wins over
/// it (`role_var`'s order: the instance's, as written or with `-` read
/// as `_`, then the role's). The key matches in both of those forms.
/// A role whose instances sb can't tell adds none, with a run-log record
/// (the resolver's reasons quote no value).
fn folders(
    read: &[Read<'_>],
    resolver: &Resolver,
    set: &HashSet<&str>,
    findings: &mut HashMap<String, Finding>,
) {
    let mut configured = Vec::new();
    for (roles, role, metadata) in read {
        let multi = matches!(metadata.instances, Instances::Multi(_));
        let sidecars: Vec<&str> = metadata
            .sidecars
            .iter()
            .filter(|sidecar| {
                sidecar
                    .location
                    .as_ref()
                    .is_some_and(|location| location.uses(&Part::Folder))
            })
            .map(|sidecar| sidecar.id.as_str())
            .collect();
        if !multi && sidecars.is_empty() {
            continue;
        }
        match resolver.instances(roles, role) {
            Ok(instances) => configured.push((role, multi, sidecars, instances)),
            Err(reason) => tracing::info!(
                role = role.as_str(),
                reason = %reason,
                "role instances unknown; its folder keys aren't checked"
            ),
        }
    }
    for (role, _, sidecars, instances) in &configured {
        for instance in instances {
            let forms = forms(instance);
            for id in sidecars {
                let pinned = forms
                    .iter()
                    .map(|form| format!("{form}_{id}_paths_location"))
                    .chain([format!("{role}_role_{id}_paths_location")])
                    .any(|key| set.contains(key.as_str()));
                if pinned {
                    continue;
                }
                for form in &forms {
                    findings
                        .entry(format!("{form}_{id}_paths_folder"))
                        .or_insert_with(|| Finding::Sidecar {
                            id: (*id).to_string(),
                            role: (*role).clone(),
                            keep: format!("{form}_{id}_paths_location"),
                        });
                }
            }
        }
    }
    for (role, multi, _, instances) in &configured {
        for instance in instances.iter().filter(|_| *multi) {
            for form in forms(instance) {
                findings
                    .entry(format!("{form}_paths_folder"))
                    .or_insert_with(|| Finding::Ignored {
                        instance: instance.clone(),
                        role: (*role).clone(),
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
fn reported(findings: &HashMap<String, Finding>, file: &str, keys: &[Key]) -> Found {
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
            Finding::Renamed {
                key: new,
                role,
                instance: None,
            } => found
                .issues
                .push(issue(format!("renamed to {new} (role {role})"))),
            Finding::Renamed {
                key: new,
                role,
                instance: Some(instance),
            } => found.issues.push(issue(format!(
                "now sets only the instance '{instance}'; use {new} to set every instance (role {role})"
            ))),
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
            // A null folder key moves nothing: `role_var` skips it.
            Finding::Sidecar { .. } if key.null => {}
            Finding::Sidecar { id, role, keep } => found.warnings.push(
                issue(format!(
                    "now moves the data path of the sidecar '{id}'; data at the old path isn't moved: set {keep} to the old path to keep it (role {role})"
                ))
                .to_string(),
            ),
        }
    }
    found
}

/// The role directories under `repository`'s `roles/` that have a
/// metadata file, by name.
fn role_names(repository: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(repository.join("roles")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| is_role_name(name))
        .filter(|name| {
            repository
                .join("roles")
                .join(name)
                .join("meta/saltbox_role.yml")
                .is_file()
        })
        .collect();
    names.sort();
    names
}

/// The root mapping's scalar keys with their positions (1-based line and
/// column, in the file as written), from saphyr-parser's events
/// (<https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/struct.Parser.html>,
/// its `Iterator` of events and spans): no tree is built (the
/// inventory's tree was the step's peak memory). Why not `parse.rs`'s
/// duplicate-key walk, which sees the same keys: it doesn't run when the
/// step was handed a loaded tree, and this pass runs only when some
/// role has metadata. A key behind an alias or a merge key (`<<`) isn't
/// read; Saltbox's inventory uses neither (cli-core's `appdata_path`).
/// The pre-pass refuses a second document, so the stream holds one.
fn top_level_keys(prepared: &Prepared) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut depth = 0usize;
    let mut mapping = false;
    let mut expect_key = false;
    for event in Parser::new_from_str(prepared.text()) {
        let Ok((event, span)) = event else {
            break;
        };
        match event {
            Event::MappingStart(..) | Event::SequenceStart(..) => {
                if depth == 1 {
                    expect_key = !expect_key;
                }
                if depth == 0 {
                    mapping = matches!(event, Event::MappingStart(..));
                    expect_key = true;
                }
                depth += 1;
            }
            Event::MappingEnd | Event::SequenceEnd => depth = depth.saturating_sub(1),
            // Each node directly in the root mapping is a key, then a
            // value, in turn: a collection there toggles at its start.
            Event::Scalar(text, style, _, tag) if depth == 1 => {
                if mapping && expect_key {
                    let start = prepared.original(&span.start);
                    keys.push(Key {
                        name: text.to_string(),
                        line: start.line(),
                        column: start.col() + 1,
                        null: false,
                    });
                } else if let Some(key) = keys.last_mut().filter(|_| mapping) {
                    // PyYAML's `!!null` constructor ignores the text.
                    key.null = tag.as_deref().map(short_tag).as_deref() == Some("!!null")
                        || resolve(&text, style, tag.as_deref()) == Ok(Value::Null);
                }
                expect_key = !expect_key;
            }
            Event::Alias(_) if depth == 1 => expect_key = !expect_key,
            _ => {}
        }
    }
    keys
}

#[cfg(test)]
mod tests;
