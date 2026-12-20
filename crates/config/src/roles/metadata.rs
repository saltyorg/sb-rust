//! A Saltbox role's metadata file, schema 1, read strictly into sb's own
//! types (the announcement-conditions spec, "Inputs", D15; Saltbox's
//! `schema/saltbox_role.v1.md` and its JSON Schema, which sb never
//! reads). Anything outside the format is a reason the role is unknown,
//! never a guess: an unknown field, a value that isn't double-quoted, a
//! tag, a placeholder outside the grammar or out of its place, a `paths`
//! that has neither both `folder` and `location` nor `shared_with` alone,
//! or another version.
//!
//! Why not serde: schema 1 turns on a scalar's style (double-quoted) and
//! its tags, which serde's data model doesn't carry; Saltbox's files stay
//! on saphyr's tree (ADR-004).

use std::fmt;
use std::path::Path;

use saphyr::{MarkedYamlOwned, ScalarStyle, YamlDataOwned};
use saphyr_parser::Event;
use sb_cli_core::config::yaml;

use crate::issue::Issue;
use crate::parse::Parse;

/// The file's name, as its YAML issues name it.
const FILE: &str = "saltbox_role.yml";

/// Where a metadata file is, which decides whether it has `retired:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `roles/<role>/meta/saltbox_role.yml`, of a role the repository has.
    Live,
    /// `roles_retired/<role>.yml`, of a role it has removed.
    Retired,
}

/// A role's metadata, as its file declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub instances: Instances,
    /// `None`: the role has no appdata folder.
    pub paths: Option<Paths>,
    /// In the file's order.
    pub renamed_from: Vec<Renamed>,
    /// The date a `roles_retired/` file says the role was removed.
    pub retired: Option<String>,
}

/// The instance model: `<role>_name`'s default for a role without an
/// instance loop, or `<role>_instances`' for one with it (empty: users
/// list their own).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instances {
    Single(String),
    Multi(Vec<String>),
}

/// The role's appdata folder: its own templates, or another role's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paths {
    /// `<role>_role_paths_folder` and `<role>_role_paths_location`'s
    /// defaults, both written in the file.
    Own {
        folder: Template,
        location: Template,
    },
    /// The role uses this role's folder and location as its own.
    SharedWith(String),
}

/// A variable of this role that replaced older names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renamed {
    pub key: String,
    /// The exact old names, in the file's order.
    pub old: Vec<String>,
}

/// A template: literal text and placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template(Vec<Part>);

/// A piece of a [`Template`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Appdata,
    Name,
    Folder,
}

impl Part {
    /// A placeholder's text, as written; none for text.
    fn placeholder(&self) -> Option<&'static str> {
        Some(match self {
            Self::Text(_) => return None,
            Self::Appdata => "{appdata}",
            Self::Name => "{name}",
            Self::Folder => "{folder}",
        })
    }
}

impl Template {
    /// `text` as a template, or the reason it isn't one: Jinja, a brace
    /// that isn't one of the three placeholders, or a character outside
    /// `[A-Za-z0-9_./-]`.
    ///
    /// # Errors
    ///
    /// The reason, as above.
    pub fn parse(text: &str) -> Result<Self, String> {
        if ["{{", "{%", "{#"].iter().any(|open| text.contains(open)) {
            return Err("a template holds no Jinja".to_string());
        }
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            if c == '{' {
                let end = rest.find('}').map_or(rest.len(), |end| end + 1);
                let written = &rest[..end];
                parts.push(match written {
                    "{appdata}" => Part::Appdata,
                    "{name}" => Part::Name,
                    "{folder}" => Part::Folder,
                    _ => return Err(format!("`{written}` isn't a placeholder")),
                });
                rest = &rest[end..];
            } else if c.is_ascii_alphanumeric() || "_./-".contains(c) {
                if let Some(Part::Text(literal)) = parts.last_mut() {
                    literal.push(c);
                } else {
                    parts.push(Part::Text(c.to_string()));
                }
                rest = &rest[c.len_utf8()..];
            } else {
                return Err(format!("`{c}` can't be in a template"));
            }
        }
        Ok(Self(parts))
    }

    /// Its parts, in order.
    #[must_use]
    pub fn parts(&self) -> &[Part] {
        &self.0
    }

    /// Its path components, split at each `/` in its text.
    fn components(&self) -> Vec<Vec<Part>> {
        let mut components = vec![Vec::new()];
        for part in &self.0 {
            let Part::Text(text) = part else {
                if let Some(last) = components.last_mut() {
                    last.push(part.clone());
                }
                continue;
            };
            for (index, piece) in text.split('/').enumerate() {
                if index > 0 {
                    components.push(Vec::new());
                }
                if !piece.is_empty()
                    && let Some(last) = components.last_mut()
                {
                    last.push(Part::Text(piece.to_string()));
                }
            }
        }
        components
    }

    /// Whether it uses `placeholder`.
    fn uses(&self, placeholder: &Part) -> bool {
        self.0.contains(placeholder)
    }
}

/// As written.
impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in &self.0 {
            match part {
                Part::Text(text) => f.write_str(text)?,
                other => f.write_str(other.placeholder().unwrap_or_default())?,
            }
        }
        Ok(())
    }
}

/// The field a template fills, which decides the placeholders it may use
/// and its shape (the semantics page's "Rules the JSON Schema doesn't
/// state").
#[derive(Clone, Copy)]
enum Field {
    /// A relative folder: `{name}` and text.
    Folder,
    /// An absolute location: `{appdata}/` first, then `{name}`,
    /// `{folder}` and text.
    Location,
}

/// The reason `template` can't fill `field`, as the rest of a message that
/// names the field and the template: `: <reason>` or ` <reason>`.
fn misplaced(template: &Template, field: Field) -> Option<String> {
    let components = template.components();
    match field {
        Field::Folder => {
            if let Some(part) = [Part::Appdata, Part::Folder]
                .iter()
                .find(|p| template.uses(p))
            {
                let written = part.placeholder().unwrap_or_default();
                return Some(format!(": a folder can't use `{written}`"));
            }
            if components.first().is_some_and(Vec::is_empty) {
                return Some(" is absolute; a folder is relative".to_string());
            }
        }
        Field::Location => {
            let first = components.first().map_or(&[][..], Vec::as_slice);
            if !matches!(first.first(), Some(Part::Appdata)) {
                return Some(" doesn't start with `{appdata}`".to_string());
            }
            for (index, component) in components.iter().enumerate() {
                if component.contains(&Part::Appdata) && (index > 0 || component.len() > 1) {
                    return Some(": `{appdata}` is only its first component".to_string());
                }
            }
            if components.len() == 1 {
                return Some(" names no folder under it".to_string());
            }
        }
    }
    for component in &components {
        match component.as_slice() {
            [] => return Some(" has an empty component".to_string()),
            [Part::Text(text)] if text == "." || text == ".." => {
                return Some(format!(" has a `{text}` component"));
            }
            _ => {}
        }
    }
    None
}

/// `role`'s metadata file at `path` (`retired`: a `roles_retired/` file),
/// read as cli-core reads a config file (a size cap, links followed) and
/// loaded through ADR-022's pre-pass and loader.
///
/// # Errors
///
/// The reason the role is unknown: no file, one that can't be read or
/// isn't YAML Ansible accepts, or one outside schema 1.
pub fn read(path: &Path, role: &str, place: Place) -> Result<Metadata, String> {
    let text = match sb_cli_core::config::read_small(path) {
        Ok(Some(text)) => text,
        Ok(None) => return Err("there's no metadata file".to_string()),
        Err(err) => return Err(format!("it can't be read: {err}")),
    };
    let mut refused = Refused(None);
    let Parse { prepared, loaded } =
        crate::parse::read_observing(FILE, &text, |event| refused.record(event))
            .map_err(|issues| not_yaml(&issues))?;
    yaml::with_stack(prepared.depth(), || {
        let root = loaded
            .unwrap_or_else(|| {
                // That pass wasn't the document's: its events don't count.
                refused = Refused(None);
                crate::parse::load_observing(FILE, &prepared, |event| refused.record(event))
            })
            .map_err(|issues| not_yaml(&issues))?;
        // The version first, so a newer format reads as one.
        let fields = mapping(&root, "")?;
        version(field(&fields, "schema"))?;
        if let Some(what) = refused.0 {
            return Err(format!("it has {what}"));
        }
        decode(&fields, role, place)
    })
    .unwrap_or_else(|err| Err(format!("its reader couldn't start: {err}")))
}

/// The first anchor, alias or tag in a text's events, which schema 1
/// refuses: a value is written where it applies, as itself. The events,
/// not the loaded tree, because the tree keeps no core tag on a
/// collection (`!!map`).
struct Refused(Option<&'static str>);

impl Refused {
    fn record(&mut self, event: &Event<'_>) {
        if self.0.is_some() {
            return;
        }
        self.0 = match event {
            Event::Alias(_)
            | Event::Scalar(_, _, 1.., _)
            | Event::MappingStart(1.., _)
            | Event::SequenceStart(1.., _) => Some("an anchor or alias"),
            Event::Scalar(_, _, _, Some(_))
            | Event::MappingStart(_, Some(_))
            | Event::SequenceStart(_, Some(_)) => Some("a tag"),
            _ => None,
        };
    }
}

/// The reason for a file the loader refuses: its first issue.
fn not_yaml(issues: &[Issue]) -> String {
    let first = issues.first().map_or_else(String::new, ToString::to_string);
    format!("it isn't YAML Ansible accepts: {first}")
}

/// The `fields` of the root mapping of `role`'s file as schema 1, their
/// `schema:` checked already ([`version`]).
fn decode(
    fields: &[(String, &MarkedYamlOwned)],
    role: &str,
    place: Place,
) -> Result<Metadata, String> {
    let field = |key: &str| field(fields, key);
    known(
        fields,
        "",
        &["schema", "instances", "paths", "renamed_from", "retired"],
    )?;
    let instances = instances(field("instances").ok_or("there's no `instances`")?)?;
    let paths = field("paths").map(|node| paths(node, role)).transpose()?;
    let renamed_from = field("renamed_from")
        .map(|node| renamed_from(node, role))
        .transpose()?
        .unwrap_or_default();
    let retired = match (field("retired"), place == Place::Retired) {
        (Some(_), false) => return Err("`retired:` belongs only in roles_retired/".to_string()),
        (None, true) => return Err("there's no `retired:`, which roles_retired/ needs".to_string()),
        (None, false) => None,
        (Some(node), true) => {
            let date = quoted(node, "retired")?;
            if !is_date(&date) {
                return Err(format!("`retired` `{date}` isn't a date as YYYY-MM-DD"));
            }
            Some(date)
        }
    };
    Ok(Metadata {
        instances,
        paths,
        renamed_from,
        retired,
    })
}

/// The value of `key` in `fields`.
fn field<'a>(fields: &[(String, &'a MarkedYamlOwned)], key: &str) -> Option<&'a MarkedYamlOwned> {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
}

/// `schema:`: the plain integer 1.
fn version(node: Option<&MarkedYamlOwned>) -> Result<(), String> {
    let node = node.ok_or("there's no `schema:`")?;
    match &node.data {
        YamlDataOwned::Representation(text, ScalarStyle::Plain, None)
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            if text == "1" {
                Ok(())
            } else {
                Err(format!("`schema: {text}` isn't a version sb supports"))
            }
        }
        _ => Err("`schema:` isn't a plain integer".to_string()),
    }
}

fn instances(node: &MarkedYamlOwned) -> Result<Instances, String> {
    let fields = mapping(node, "instances")?;
    known(&fields, "instances", &["single", "multi"])?;
    match fields.as_slice() {
        [] => Err("`instances` has neither `single` nor `multi`".to_string()),
        [(key, value)] if key == "single" => {
            Ok(Instances::Single(instance(value, "instances.single")?))
        }
        [(_, value)] => {
            let mut names = Vec::new();
            for (index, item) in sequence(value, "instances.multi")?.iter().enumerate() {
                let name = instance(item, &format!("instances.multi[{index}]"))?;
                if names.contains(&name) {
                    return Err(format!("`instances.multi` lists `{name}` twice"));
                }
                names.push(name);
            }
            Ok(Instances::Multi(names))
        }
        _ => Err("`instances` has both `single` and `multi`".to_string()),
    }
}

fn paths(node: &MarkedYamlOwned, role: &str) -> Result<Paths, String> {
    let fields = mapping(node, "paths")?;
    known(&fields, "paths", &["folder", "location", "shared_with"])?;
    let field = |key: &str| fields.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
    if let Some(shared) = field("shared_with") {
        if let Some((other, _)) = fields.iter().find(|(k, _)| k != "shared_with") {
            return Err(format!(
                "`paths` has `shared_with` and `{other}`; `shared_with` stands alone"
            ));
        }
        let other = role_name(shared, "paths.shared_with")?;
        if other == role {
            return Err(format!("`paths.shared_with` names role {role} itself"));
        }
        return Ok(Paths::SharedWith(other));
    }
    let template = |key: &str, kind: Field| {
        field(key)
            .map(|node| template_of(node, &format!("paths.{key}"), kind))
            .transpose()
    };
    let folder = template("folder", Field::Folder)?;
    let location = template("location", Field::Location)?;
    match (folder, location) {
        (Some(folder), Some(location)) => Ok(Paths::Own { folder, location }),
        (None, _) => Err(missing("folder")),
        (_, None) => Err(missing("location")),
    }
}

/// The reason for a `paths` without `key` or `shared_with`.
fn missing(key: &str) -> String {
    format!("`paths` has no `{key}`; it needs `folder` and `location`, or `shared_with`")
}

fn renamed_from(node: &MarkedYamlOwned, role: &str) -> Result<Vec<Renamed>, String> {
    let entries = mapping(node, "renamed_from")?;
    if entries.is_empty() {
        return Err("`renamed_from` is empty".to_string());
    }
    let prefix = format!("{role}_");
    let renamed = entries
        .iter()
        .map(|(key, value)| {
            let at = format!("renamed_from.{key}");
            if !is_role_name(key) {
                return Err(format!(
                    "`renamed_from` has `{key}`, which isn't a variable name"
                ));
            }
            if !key.starts_with(&prefix) {
                return Err(format!(
                    "`{at}` isn't one of role {role}'s variables (`{prefix}…`)"
                ));
            }
            let items = sequence(value, &at)?;
            if items.is_empty() {
                return Err(format!("`{at}` lists no old name"));
            }
            let mut old: Vec<String> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let here = format!("{at}[{index}]");
                let fields = mapping(item, &here)?;
                known(&fields, &here, &["name"])?;
                let field = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| *v);
                let name_at = format!("{here}.name");
                let name = quoted(
                    field("name").ok_or_else(|| format!("`{here}` has no `name`"))?,
                    &name_at,
                )?;
                if !is_role_name(&name) {
                    return Err(format!("`{name_at}` `{name}` isn't a variable name"));
                }
                if old.contains(&name) {
                    return Err(format!("`{at}` lists `{name}` twice"));
                }
                old.push(name);
            }
            Ok(Renamed {
                key: key.clone(),
                old,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    // An old name means one thing: never a current key, never two keys'.
    for (index, entry) in renamed.iter().enumerate() {
        for old in &entry.old {
            let at = format!("renamed_from.{}", entry.key);
            if renamed.iter().any(|other| other.key == *old) {
                return Err(format!(
                    "`{at}` lists `{old}`, which is also a key of `renamed_from`"
                ));
            }
            if let Some(earlier) = renamed[..index]
                .iter()
                .find(|other| other.old.contains(old))
            {
                return Err(format!(
                    "`{at}` lists `{old}`, which `renamed_from.{}` lists too",
                    earlier.key
                ));
            }
        }
    }
    Ok(renamed)
}

/// The double-quoted template at `node` (`at`), checked for `field`.
fn template_of(node: &MarkedYamlOwned, at: &str, field: Field) -> Result<Template, String> {
    let text = quoted(node, at)?;
    if text.is_empty() {
        return Err(format!("`{at}` is empty"));
    }
    let template = Template::parse(&text).map_err(|reason| format!("`{at}` `{text}`: {reason}"))?;
    match misplaced(&template, field) {
        Some(rest) => Err(format!("`{at}` `{text}`{rest}")),
        None => Ok(template),
    }
}

/// The mapping at `node` (`at`: its path, empty for the root), its keys'
/// text in order. A tag anywhere is refused.
fn mapping<'a>(
    node: &'a MarkedYamlOwned,
    at: &str,
) -> Result<Vec<(String, &'a MarkedYamlOwned)>, String> {
    let YamlDataOwned::Mapping(map) = &untagged(node, at)?.data else {
        return Err(format!("`{at}` isn't a mapping"));
    };
    map.iter()
        .map(|(key, value)| match &untagged(key, at)?.data {
            YamlDataOwned::Representation(text, _, _) => Ok((text.clone(), value)),
            _ => Err(format!("`{at}` has a key that isn't text")),
        })
        .collect()
}

/// The sequence at `node`.
fn sequence<'a>(node: &'a MarkedYamlOwned, at: &str) -> Result<&'a [MarkedYamlOwned], String> {
    match &untagged(node, at)?.data {
        YamlDataOwned::Sequence(items) => Ok(items),
        _ => Err(format!("`{at}` isn't a sequence")),
    }
}

/// The double-quoted string at `node`.
fn quoted(node: &MarkedYamlOwned, at: &str) -> Result<String, String> {
    match &untagged(node, at)?.data {
        YamlDataOwned::Representation(text, ScalarStyle::DoubleQuoted, _) => Ok(text.clone()),
        _ => Err(format!("`{at}` isn't a double-quoted string")),
    }
}

/// `node`, refused when it has a tag (on a collection, or a scalar's own).
fn untagged<'a>(node: &'a MarkedYamlOwned, at: &str) -> Result<&'a MarkedYamlOwned, String> {
    match &node.data {
        YamlDataOwned::Tagged(..) | YamlDataOwned::Representation(_, _, Some(_)) => {
            Err(format!("`{at}` has a tag"))
        }
        _ => Ok(node),
    }
}

/// Refuses a field of `fields` (at `at`) outside `allowed`.
fn known(fields: &[(String, &MarkedYamlOwned)], at: &str, allowed: &[&str]) -> Result<(), String> {
    match fields
        .iter()
        .find(|(key, _)| !allowed.contains(&key.as_str()))
    {
        None => Ok(()),
        Some((key, _)) if at.is_empty() => Err(format!("unknown field `{key}`")),
        Some((key, _)) => Err(format!("`{at}`: unknown field `{key}`")),
    }
}

/// The double-quoted instance name at `node`, one Docker accepts as a
/// container name (sb-config's `is_docker_name`).
fn instance(node: &MarkedYamlOwned, at: &str) -> Result<String, String> {
    let name = quoted(node, at)?;
    if super::is_docker_name(&name) {
        Ok(name)
    } else {
        Err(format!("`{at}` `{name}` isn't an instance name"))
    }
}

/// The double-quoted role name at `node`.
fn role_name(node: &MarkedYamlOwned, at: &str) -> Result<String, String> {
    let name = quoted(node, at)?;
    if is_role_name(&name) {
        Ok(name)
    } else {
        Err(format!("`{at}` `{name}` isn't a role name"))
    }
}

/// A role's or a variable's name: `^[a-z][a-z0-9_]*$`.
#[must_use]
pub fn is_role_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `YYYY-MM-DD`, as the JSON Schema's pattern has it
/// (`^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$`). Why not regex
/// or jiff: three fixed-width checks need no compiled pattern, and jiff's
/// date parser checks the calendar (refusing `2027-02-30`, which the
/// pattern accepts) and takes more than a date.
fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|b| b.iter().all(u8::is_ascii_digit))
    };
    let number = |range: std::ops::Range<usize>| {
        text.get(range)
            .and_then(|t| t.parse::<u8>().ok())
            .unwrap_or(0)
    };
    bytes.len() == 10
        && digits(0..4)
        && bytes.get(4) == Some(&b'-')
        && digits(5..7)
        && bytes.get(7) == Some(&b'-')
        && digits(8..10)
        && (1..=12).contains(&number(5..7))
        && (1..=31).contains(&number(8..10))
}

#[cfg(test)]
mod tests;
