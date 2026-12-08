//! An entry's `conditions` (the announcement-conditions spec, "The
//! `conditions` key" and "Deciding an entry"): the type and its decoder
//! from the file's nodes. A malformed `conditions` isn't a file-level
//! issue: the entry keeps the first problem found, and the gate hides it
//! (decision D3), so the rest of the file still loads.

use saphyr::{MarkedYamlOwned, YamlDataOwned};
use sb_config::scalar::{Value, resolve};

use super::{get, kind, null, untagged};

/// Nesting limit: a condition in `conditions` is at depth 1, and each
/// `any`, `all` or `not` adds one.
pub const MAX_DEPTH: usize = 4;

/// Conditions per entry, `any`, `all` and `not` counted with their
/// members.
pub const MAX_CONDITIONS: usize = 32;

/// The `conditions` contract versions sb reads (decision D21).
const SUPPORTED_SCHEMAS: [i128; 1] = [1];

/// The kinds, in the spec's order, for the unknown-kind message.
const KINDS: &str = "folder, file, folder_match, file_match, role, any, all and not";

/// What an entry's `conditions` came to when the file was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Conditions {
    /// No `conditions` key, or a null one.
    #[default]
    None,
    /// Every one must hold; an empty list holds.
    Valid(Vec<Condition>),
    /// The first problem found: the entry is hidden (D3).
    Invalid(Problem),
    /// The file names a contract version sb doesn't support: the
    /// conditions are unknown, so the entry is shown (D22).
    Unknown(String),
}

/// One condition (the spec's "Kinds").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Folder(PathSpec),
    File(PathSpec),
    FolderMatch(PathSpec),
    FileMatch(PathSpec),
    Role(RoleName),
    Any(Vec<Condition>),
    All(Vec<Condition>),
    Not(Box<Condition>),
}

/// A path or a pattern: where it starts, then its components, each a
/// name for a path and a `regex` pattern for a pattern (compiled when the
/// pattern is evaluated). Only the decoder builds one, so no component is
/// empty, `.`, `..` or holds a placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSpec {
    base: Base,
    components: Vec<String>,
}

/// A role's name: lower-case ASCII letters, digits and `_`, as Saltbox's
/// and Sandbox's role directories are named. Only the decoder builds one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleName(String);

/// A path's first component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    /// `/`.
    Root,
    /// `{appdata}`: `server_appdata_path`.
    Appdata,
    /// `{role:<name>}`: each configured instance's `_paths_location`.
    Role(RoleName),
}

/// Why a `conditions` is invalid: where (`conditions[0].any[1]`) and what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
}

/// The file's top-level `schema:` (D21): `None` when sb supports it,
/// which a missing or null key is (version 1), else why the file's
/// conditions are unknown.
pub(super) fn unsupported_schema(root: &MarkedYamlOwned) -> Option<String> {
    let node = get(root, "schema").filter(|n| !null(n))?;
    let reason = match &untagged(node).data {
        YamlDataOwned::Representation(text, style, tag) => {
            match resolve(text, *style, tag.as_ref()) {
                Ok(Value::Int(version)) if SUPPORTED_SCHEMAS.contains(&version) => return None,
                Ok(Value::Int(_)) => {
                    format!("the file's `schema: {text}` isn't a version sb supports")
                }
                _ => format!("the file's `schema:` '{text}' isn't a version number"),
            }
        }
        _ => format!(
            "the file's `schema:` is {}, not a version number",
            kind(node)
        ),
    };
    Some(reason)
}

/// An entry's `conditions` node, decoded.
pub(super) fn decode(node: Option<&MarkedYamlOwned>) -> Conditions {
    let path = "conditions";
    let Some(node) = node.filter(|n| !null(n)) else {
        return Conditions::None;
    };
    let list = match list(node, path, 0) {
        Ok(list) => list,
        Err(problem) => return Conditions::Invalid(problem),
    };
    let count: usize = list.iter().map(Condition::count).sum();
    if count > MAX_CONDITIONS {
        return Conditions::Invalid(Problem {
            path: path.to_string(),
            message: format!("has {count} conditions; at most {MAX_CONDITIONS}"),
        });
    }
    Conditions::Valid(list)
}

impl Condition {
    /// This condition and every one inside it.
    fn count(&self) -> usize {
        1 + match self {
            Self::Any(list) | Self::All(list) => list.iter().map(Self::count).sum(),
            Self::Not(inner) => inner.count(),
            _ => 0,
        }
    }
}

fn problem(path: &str, message: impl Into<String>) -> Problem {
    Problem {
        path: path.to_string(),
        message: message.into(),
    }
}

/// A list of conditions at `path`, whose members are at `depth + 1`.
fn list(node: &MarkedYamlOwned, path: &str, depth: usize) -> Result<Vec<Condition>, Problem> {
    let YamlDataOwned::Sequence(items) = &untagged(node).data else {
        return Err(problem(path, format!("must be a list, not {}", kind(node))));
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| condition(item, &format!("{path}[{index}]"), depth + 1))
        .collect()
}

/// One condition at `path` and `depth`: a mapping with exactly one kind.
fn condition(node: &MarkedYamlOwned, path: &str, depth: usize) -> Result<Condition, Problem> {
    if depth > MAX_DEPTH {
        return Err(problem(path, format!("nested deeper than {MAX_DEPTH}")));
    }
    let YamlDataOwned::Mapping(map) = &untagged(node).data else {
        return Err(problem(
            path,
            format!("must be a mapping with one kind, not {}", kind(node)),
        ));
    };
    let keys: Vec<String> = map.keys().map(key_text).collect();
    let [key] = keys.as_slice() else {
        let message = if keys.is_empty() {
            "has no kind; a condition has exactly one".to_string()
        } else {
            format!(
                "has {} kinds ({}); a condition has exactly one",
                keys.len(),
                keys.join(", ")
            )
        };
        return Err(problem(path, message));
    };
    let value = map.values().next();
    let here = format!("{path}.{key}");
    match key.as_str() {
        "folder" => Ok(Condition::Folder(path_spec(value, &here)?)),
        "file" => Ok(Condition::File(path_spec(value, &here)?)),
        "folder_match" => Ok(Condition::FolderMatch(path_spec(value, &here)?)),
        "file_match" => Ok(Condition::FileMatch(path_spec(value, &here)?)),
        "role" => Ok(Condition::Role(role_name(string(value, &here)?, &here)?)),
        "any" | "all" => {
            let members = match value.filter(|n| !null(n)) {
                Some(node) => list(node, &here, depth)?,
                None => Vec::new(),
            };
            if members.is_empty() {
                return Err(problem(&here, "is empty"));
            }
            Ok(if key == "any" {
                Condition::Any(members)
            } else {
                Condition::All(members)
            })
        }
        "not" => {
            let inner = value
                .filter(|n| !null(n))
                .ok_or_else(|| problem(&here, "is empty"))?;
            Ok(Condition::Not(Box::new(condition(
                inner,
                &here,
                depth + 1,
            )?)))
        }
        other => Err(problem(
            path,
            format!("unknown kind `{other}`; the kinds are {KINDS}"),
        )),
    }
}

/// A mapping key's text (a collection as a key reads as its kind).
fn key_text(node: &MarkedYamlOwned) -> String {
    match &untagged(node).data {
        YamlDataOwned::Representation(text, ..) => text.clone(),
        _ => kind(node).to_string(),
    }
}

/// A string value: a scalar that resolves to a string (quoted, or plain
/// text that isn't a number, a bool, null or a timestamp).
fn string(node: Option<&MarkedYamlOwned>, path: &str) -> Result<String, Problem> {
    let Some(node) = node.filter(|n| !null(n)) else {
        return Err(problem(path, "is empty"));
    };
    let YamlDataOwned::Representation(text, style, tag) = &untagged(node).data else {
        return Err(problem(
            path,
            format!("must be a string, not {}", kind(node)),
        ));
    };
    match resolve(text, *style, tag.as_ref()) {
        Ok(Value::Str(value)) if value.is_empty() => Err(problem(path, "is empty")),
        Ok(Value::Str(value)) => Ok(value),
        Ok(_) => Err(problem(path, format!("`{text}` must be a string"))),
        Err(message) => Err(problem(path, message)),
    }
}

/// `name` as a [`RoleName`], when it is one.
fn role_name(name: String, path: &str) -> Result<RoleName, Problem> {
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if valid {
        Ok(RoleName(name))
    } else {
        Err(problem(
            path,
            format!("`{name}` isn't a role name (lower-case letters, digits and _)"),
        ))
    }
}

/// Whether a component is written as a placeholder: `{word}` or
/// `{word:…}`, the word lower-case letters and `_`. A regex repetition
/// (`{2}`, `a{2,3}`) isn't one.
fn placeholder(component: &str) -> Option<&str> {
    let inner = component.strip_prefix('{')?.strip_suffix('}')?;
    let word = inner.split_once(':').map_or(inner, |(word, _)| word);
    (!word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).then_some(inner)
}

/// Whether `component` holds a placeholder anywhere in it (`{appdata}-old`,
/// `{role:sonarr}.bak`).
fn holds_placeholder(component: &str) -> bool {
    component.match_indices('{').any(|(start, _)| {
        component[start..]
            .find('}')
            .is_some_and(|end| placeholder(&component[start..=start + end]).is_some())
    })
}

/// A path or pattern (the spec's "Paths and patterns"): absolute, or a
/// placeholder as its whole first component; no empty, `.` or `..`
/// component; no placeholder anywhere else. Split on `/` as written: why
/// not `std::path::Path::components`: it drops repeated separators and
/// `.` components, which the spec rejects with their own messages
/// (<https://doc.rust-lang.org/std/path/struct.Path.html#method.components>).
fn path_spec(node: Option<&MarkedYamlOwned>, path: &str) -> Result<PathSpec, Problem> {
    let text = string(node, path)?;
    let (base, rest) = if let Some(rest) = text.strip_prefix('/') {
        (Base::Root, Some(rest))
    } else {
        let (first, rest) = text
            .split_once('/')
            .map_or((text.as_str(), None), |(first, rest)| (first, Some(rest)));
        let Some(inner) = placeholder(first) else {
            return Err(problem(
                path,
                format!("`{text}` isn't an absolute path or a placeholder"),
            ));
        };
        let base = match inner.split_once(':') {
            None if inner == "appdata" => Base::Appdata,
            Some(("role", name)) => Base::Role(role_name(name.to_string(), path)?),
            _ => {
                return Err(problem(
                    path,
                    format!(
                        "`{first}` isn't a placeholder; they are {{appdata}} and {{role:<name>}}"
                    ),
                ));
            }
        };
        (base, rest)
    };
    let mut components = Vec::new();
    for component in rest.map(|rest| rest.split('/')).into_iter().flatten() {
        let fault = match component {
            "" => Some("has an empty component".to_string()),
            "." | ".." => Some(format!("has a `{component}` component")),
            _ if holds_placeholder(component) => {
                Some("has a placeholder that isn't its whole first component".to_string())
            }
            _ => None,
        };
        if let Some(fault) = fault {
            return Err(problem(path, format!("`{text}` {fault}")));
        }
        components.push(component.to_string());
    }
    Ok(PathSpec { base, components })
}

#[cfg(test)]
mod tests;
