//! `localhost.yml` as the role resolver reads it (the announcement-conditions
//! spec, "Inputs"): once per run, through ADR-022's pre-pass and loader, so
//! sb accepts what Ansible accepts. A file sb can't read exactly is unknown
//! as a whole; a value Ansible's YAML 1.1 reads as anything but a string is
//! unknown on its own. No reason quotes a value (the spec's Never list:
//! values aren't logged), only keys.

use std::collections::HashMap;
use std::path::Path;

use saphyr::{MarkedYamlOwned, ScalarStyle, YamlDataOwned};
use sb_cli_core::config::yaml;

use super::MAX_VALUE;
use crate::scalar::is_yaml11_string;

/// The file's name, as its issues name it.
const FILE: &str = "localhost.yml";

/// The inventory's keys and what each is set to. Only this view is kept,
/// its mappings at most [`MAX_DEPTH`] deep: the tree is walked and dropped
/// within the reader's stack (`yaml::with_stack`), since a tree deeper
/// than `yaml::SHALLOW` can't be dropped on an ordinary thread's.
#[derive(Debug)]
pub struct Inventory {
    root: Fields,
}

/// How deep the inventory's mappings are kept, its root the first; a
/// mapping deeper is unknown.
pub(crate) const MAX_DEPTH: usize = 16;

/// A mapping's keys, each a string as Ansible reads it, and what each is
/// set to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    entries: HashMap<String, Setting>,
    /// What may set a key it doesn't name.
    gap: Option<Gap>,
}

/// What may set a key a mapping doesn't name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// A merge key (`<<`): saphyr keeps it as a key and doesn't merge.
    Merge,
    /// A key sb can't read as a string (a tag, an alias, a collection),
    /// which may be any name.
    Key,
}

impl Gap {
    /// Why a key the mapping doesn't name is unknown.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Merge => "a merge key (`<<`) may set it",
            Self::Key => "a key sb can't read may set it",
        }
    }
}

impl Fields {
    /// What it sets `key` to.
    #[must_use]
    pub fn get(&self, key: &str) -> Setting {
        match self.entry(key) {
            Ok(Some(setting)) => setting.clone(),
            Ok(None) => Setting::Absent,
            Err(gap) => Setting::Unknown(gap.reason().to_string()),
        }
    }

    /// What it sets `key` to: none when it doesn't, or what may.
    pub(crate) fn entry(&self, key: &str) -> Result<Option<&Setting>, Gap> {
        match (self.entries.get(key), self.gap) {
            (Some(setting), _) => Ok(Some(setting)),
            (None, Some(gap)) => Err(gap),
            (None, None) => Ok(None),
        }
    }
}

/// What the inventory says about a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// The key isn't there: the next source in precedence answers.
    Absent,
    /// A YAML 1.1 null (`~`, `null` or nothing), which `role_var` passes
    /// over.
    Null,
    /// A string, as Ansible reads it, which Ansible templates.
    Text(String),
    /// A string tagged `!unsafe`, which Ansible never templates.
    Unsafe(String),
    /// A sequence: each item a string, or the reason one isn't.
    List(Vec<Result<String, String>>),
    /// A mapping.
    Mapping(Fields),
    /// Anything else, with the reason sb can't use it.
    Unknown(String),
}

impl Inventory {
    /// The inventory at `path`; a missing file is an empty one.
    ///
    /// # Errors
    ///
    /// The reason it's unknown: it can't be read, or it isn't YAML Ansible
    /// accepts (a duplicate key among the rest), or its root isn't a
    /// mapping.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = match sb_cli_core::config::read_inventory(path) {
            Ok(Some(text)) => text,
            Ok(None) => String::new(),
            Err(err) => return Err(format!("the inventory can't be read: {err}")),
        };
        Self::parse(&text)
    }

    /// The inventory whose text is `text`.
    ///
    /// # Errors
    ///
    /// As [`Inventory::read`].
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        Self::parse_file(FILE, text).map_err(|reason| format!("the inventory {reason}"))
    }

    /// The variables file `file` (as its issues name it) whose text is
    /// `text`, read as the inventory is.
    ///
    /// # Errors
    ///
    /// The rest of a sentence about the file: it isn't YAML Ansible
    /// accepts, or its reader couldn't start.
    pub(crate) fn parse_file(file: &str, text: &str) -> Result<Self, String> {
        let not_yaml = |issues: &[crate::issue::Issue]| {
            let first = issues.first().map_or_else(String::new, ToString::to_string);
            format!("isn't YAML Ansible accepts: {first}")
        };
        let prepared = crate::parse::prepare(file, text).map_err(|issues| not_yaml(&issues))?;
        yaml::with_stack(prepared.depth(), || {
            let root = crate::parse::load(file, &prepared).map_err(|issues| not_yaml(&issues))?;
            Self::flatten(&root)
        })
        .unwrap_or_else(|err| Err(format!("has a reader that couldn't start: {err}")))
    }

    /// The view of the root mapping `root`. Why not saphyr's
    /// `as_mapping_get`: it looks a key up as a resolved string, and sb's
    /// loader keeps scalars as written (`early_parse(false)`).
    fn flatten(root: &MarkedYamlOwned) -> Result<Self, String> {
        let YamlDataOwned::Mapping(map) = &root.data else {
            return Err("the inventory's root isn't a mapping".to_string());
        };
        Ok(Self {
            root: fields(map, 1),
        })
    }

    /// What may set a key its root doesn't name.
    pub(crate) const fn gap(&self) -> Option<Gap> {
        self.root.gap
    }

    /// Its top-level settings, by name.
    pub(crate) fn into_settings(self) -> impl Iterator<Item = (String, Setting)> {
        self.root.entries.into_iter()
    }

    /// What it sets `key` to, at the top level.
    pub(crate) fn entry(&self, key: &str) -> Result<Option<&Setting>, Gap> {
        self.root.entry(key)
    }

    /// What it sets `key` to.
    #[must_use]
    pub fn get(&self, key: &str) -> Setting {
        self.root.get(key)
    }
}

/// The mapping `map`, at depth `level`. A plain key YAML 1.1 reads as
/// anything but a string (`yes`, `1`, `~`) is left out: Ansible's key is
/// a bool, a number or a null, which no reference names.
fn fields(map: &saphyr::AnnotatedMappingOwned<MarkedYamlOwned>, level: usize) -> Fields {
    let mut found = Fields {
        entries: HashMap::with_capacity(map.len()),
        gap: None,
    };
    for (key, node) in map {
        let YamlDataOwned::Representation(name, style, None) = &key.data else {
            found.gap = found.gap.or(Some(Gap::Key));
            continue;
        };
        if *style == ScalarStyle::Plain {
            if name == "<<" {
                found.gap = Some(Gap::Merge);
                continue;
            }
            if !is_yaml11_string(name) {
                continue;
            }
        }
        let setting = match &node.data {
            YamlDataOwned::Sequence(items) => Setting::List(items.iter().map(item).collect()),
            YamlDataOwned::Mapping(_) if level >= MAX_DEPTH => {
                Setting::Unknown(format!("mappings nest deeper than {MAX_DEPTH}"))
            }
            YamlDataOwned::Mapping(map) => Setting::Mapping(fields(map, level + 1)),
            _ => scalar(node),
        };
        found.entries.insert(name.clone(), setting);
    }
    found
}

/// A list's item: its string, or the reason sb can't use it.
fn item(node: &MarkedYamlOwned) -> Result<String, String> {
    match scalar(node) {
        Setting::Text(value) | Setting::Unsafe(value) => Ok(value),
        Setting::Null => Err("it's null".to_string()),
        Setting::Unknown(reason) => Err(reason),
        Setting::Absent | Setting::List(_) => Err("it's a list".to_string()),
        Setting::Mapping(_) => Err("it's a mapping".to_string()),
    }
}

/// What the value `node` (not a list) is to Ansible: a string, an
/// `!unsafe` one, a null, or unknown for a collection, a tag other than
/// Ansible's `!unsafe`, or a plain scalar another of YAML 1.1's implicit
/// types matches.
fn scalar(node: &MarkedYamlOwned) -> Setting {
    let reason = match &node.data {
        YamlDataOwned::Representation(value, style, tag) => {
            // Ansible's `!unsafe` constructor types its text as a plain
            // scalar, quoted or not, then marks a string never to template.
            let unsafe_tag = match tag {
                Some(tag) if tag.handle == "!" && tag.suffix == "unsafe" => true,
                Some(_) => return Setting::Unknown("it has a tag".to_string()),
                None => false,
            };
            if *style != ScalarStyle::Plain && !unsafe_tag {
                if value.len() > MAX_VALUE {
                    return Setting::Unknown(format!("it's longer than {MAX_VALUE} bytes"));
                }
                return Setting::Text(value.clone());
            }
            if is_yaml11_string(value) {
                if value.len() > MAX_VALUE {
                    return Setting::Unknown(format!("it's longer than {MAX_VALUE} bytes"));
                }
                return if unsafe_tag {
                    Setting::Unsafe(value.clone())
                } else {
                    Setting::Text(value.clone())
                };
            }
            if matches!(value.as_str(), "" | "~" | "null" | "Null" | "NULL") {
                return Setting::Null;
            }
            "YAML 1.1 reads it as something other than a string".to_string()
        }
        YamlDataOwned::Tagged(..) => "it has a tag".to_string(),
        YamlDataOwned::Mapping(_) => "it's a mapping".to_string(),
        YamlDataOwned::Sequence(_) => "it's a list".to_string(),
        _ => "it isn't a string".to_string(),
    };
    Setting::Unknown(reason)
}

#[cfg(test)]
mod tests;
