//! `localhost.yml` as the role resolver reads it (the announcement-conditions
//! spec, "Inputs"): once per run, through ADR-022's pre-pass and loader, so
//! sb accepts what Ansible accepts. A file sb can't read exactly is unknown
//! as a whole; a value Ansible's YAML 1.1 reads as anything but a string is
//! unknown on its own.

use std::path::Path;
use std::sync::LazyLock;

use saphyr::{MarkedYamlOwned, ScalarStyle, YamlDataOwned};
use sb_cli_core::config::yaml;

/// The file's name, as its issues name it.
const FILE: &str = "localhost.yml";

/// The inventory's top-level keys and what each is set to. Only this view
/// is kept: the tree is walked and dropped within the reader's stack
/// (`yaml::with_stack`), since a tree deeper than `yaml::SHALLOW` can't be
/// dropped on an ordinary thread's.
#[derive(Debug)]
pub struct Inventory {
    settings: Vec<(String, Setting)>,
    /// The root has a merge key (`<<`), which may set any key it doesn't
    /// name itself: saphyr keeps it as a key and doesn't merge.
    merged: bool,
}

/// What the inventory says about a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// The key isn't there: the next source in precedence answers.
    Absent,
    /// A string, as Ansible reads it.
    Text(String),
    /// A sequence: each item a string, or the reason one isn't.
    List(Vec<Result<String, String>>),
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
        let not_yaml = |issues: &[crate::issue::Issue]| {
            let first = issues.first().map_or_else(String::new, ToString::to_string);
            format!("the inventory isn't YAML Ansible accepts: {first}")
        };
        let prepared = crate::parse::prepare(FILE, text).map_err(|issues| not_yaml(&issues))?;
        yaml::with_stack(prepared.depth(), || {
            let root = crate::parse::load(FILE, &prepared).map_err(|issues| not_yaml(&issues))?;
            Self::flatten(&root)
        })
        .unwrap_or_else(|err| Err(format!("the inventory's reader couldn't start: {err}")))
    }

    /// The top-level view of the root mapping `root`. Why not saphyr's
    /// `as_mapping_get`: it looks a key up as a resolved string, and sb's
    /// loader keeps scalars as written (`early_parse(false)`).
    fn flatten(root: &MarkedYamlOwned) -> Result<Self, String> {
        let YamlDataOwned::Mapping(map) = &root.data else {
            return Err("the inventory's root isn't a mapping".to_string());
        };
        let mut inventory = Self {
            settings: Vec::with_capacity(map.len()),
            merged: false,
        };
        for (key, node) in map {
            let YamlDataOwned::Representation(name, style, tag) = &key.data else {
                continue;
            };
            if name == "<<" && *style == ScalarStyle::Plain && tag.is_none() {
                inventory.merged = true;
                continue;
            }
            let setting = match &node.data {
                YamlDataOwned::Sequence(items) => Setting::List(items.iter().map(text).collect()),
                _ => text(node).map_or_else(Setting::Unknown, Setting::Text),
            };
            inventory.settings.push((name.clone(), setting));
        }
        Ok(inventory)
    }

    /// What it sets `key` to.
    #[must_use]
    pub fn get(&self, key: &str) -> Setting {
        match self.settings.iter().find(|(name, _)| name == key) {
            Some((_, setting)) => setting.clone(),
            None if self.merged => Setting::Unknown("a merge key (`<<`) may set it".to_string()),
            None => Setting::Absent,
        }
    }
}

/// The string at `node`, or the reason Ansible wouldn't read it as one: a
/// collection, a tag other than Ansible's `!unsafe`, or a plain scalar one
/// of YAML 1.1's implicit types matches.
fn text(node: &MarkedYamlOwned) -> Result<String, String> {
    match &node.data {
        YamlDataOwned::Representation(value, style, tag) => {
            if tag
                .as_ref()
                .is_some_and(|tag| tag.handle != "!" || tag.suffix != "unsafe")
            {
                return Err("it has a tag".to_string());
            }
            if *style == ScalarStyle::Plain && tag.is_none() && !is_string(value) {
                return Err(format!(
                    "YAML 1.1 reads `{value}` as something other than a string"
                ));
            }
            Ok(value.clone())
        }
        YamlDataOwned::Tagged(..) => Err("it has a tag".to_string()),
        YamlDataOwned::Mapping(_) => Err("it's a mapping".to_string()),
        YamlDataOwned::Sequence(_) => Err("it's a list".to_string()),
        _ => Err("it isn't a string".to_string()),
    }
}

/// `PyYAML` 6.0.3's implicit resolvers, the ones Ansible's loader uses
/// (<https://github.com/yaml/pyyaml/blob/6.0.3/lib/yaml/resolver.py>):
/// bool, float, int, merge, null, timestamp and value, in that file's
/// order, written out of its verbose mode. Each resolver is tried only on
/// the first characters it lists, which its own pattern already implies.
/// The eighth, `yaml` (`!`, `&`, `*`), is left out: as its own comment
/// says, a plain scalar can't start with those. Why not saphyr's resolver:
/// it is YAML 1.2's core schema (no `yes`, `0755`, `_`, sexagesimals or
/// timestamps); serde-saphyr isn't in sb, and its YAML 1.1 booleans take
/// `y`, `n` and any case, which `PyYAML` reads as strings.
static IMPLICIT: LazyLock<regex::Regex> = LazyLock::new(|| {
    let patterns = [
        r"yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF",
        r"[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN)",
        r"[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+",
        r"<<",
        r"~|null|Null|NULL|",
        r"[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?(?:[Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?",
        r"=",
    ];
    let joined = patterns.map(|pattern| format!("(?:{pattern})")).join("|");
    regex::Regex::new(&format!("^(?:{joined})$")).expect("PyYAML's implicit resolvers compile")
});

/// Whether YAML 1.1 reads the plain scalar `value` as a string.
#[must_use]
pub(crate) fn is_string(value: &str) -> bool {
    !IMPLICIT.is_match(value)
}

#[cfg(test)]
mod tests;
