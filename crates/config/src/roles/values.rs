//! The part of Jinja sb reads in a value users write (the
//! announcement-conditions spec, "Rules", D9, D12 and D26): literal text,
//! and `{{ … }}` blocks that each hold a variable name, followed by any
//! keys into its mappings. Anything else (filters, lookups, tests,
//! operators, calls, indexes, statements, comments, whitespace control)
//! is a reason the value is unknown. Why not a Jinja
//! library: the subset is the whole contract, and the spec keeps sb free
//! of a template engine (D12); a bare name is Jinja's `NAME` token,
//! `[A-Za-z_][A-Za-z0-9_]*` in ASCII
//! (<https://jinja.palletsprojects.com/en/stable/templates/#variables>).

use std::fmt;

/// A piece of a user's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece<'t> {
    /// Text, as written.
    Text(&'t str),
    /// A `{{ … }}` block's reference.
    Var(Reference<'t>),
}

/// A variable, and the keys a reference follows into its mappings
/// (`user.name`, `user['name']`), as Jinja's `getattr` and `getitem` find
/// a dict's keys (<https://jinja.palletsprojects.com/en/stable/templates/#variables>).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reference<'t> {
    /// The variable's name.
    pub(crate) name: &'t str,
    /// The keys, outermost first.
    pub(crate) keys: Vec<&'t str>,
}

impl<'t> Reference<'t> {
    /// The variable `name`, with no keys.
    pub(crate) const fn bare(name: &'t str) -> Self {
        Self {
            name,
            keys: Vec::new(),
        }
    }
}

impl fmt::Display for Reference<'_> {
    /// As written with dots where a key is a name, else subscripts, quoted
    /// with the quote the key doesn't hold (a subscript's key holds at most
    /// one kind).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)?;
        for key in &self.keys {
            if is_name(key) {
                write!(f, ".{key}")?;
            } else if key.contains('\'') {
                write!(f, "[\"{key}\"]")?;
            } else {
                write!(f, "['{key}']")?;
            }
        }
        Ok(())
    }
}

/// `text`'s pieces, or the reason sb doesn't read it, which quotes none of
/// `text` (values aren't logged: the spec's Never list).
pub(crate) fn pieces(text: &str) -> Result<Vec<Piece<'_>>, String> {
    if text.contains("{%") || text.contains("{#") {
        return Err("`{%` and `{#` aren't read".to_string());
    }
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        if start > 0 {
            pieces.push(Piece::Text(&rest[..start]));
        }
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or("`{{` isn't closed")?;
        let inner = &after[..end];
        let reference =
            reference(inner).map_err(|reason| format!("a `{{{{ }}}}` block {reason}"))?;
        pieces.push(Piece::Var(reference));
        rest = &after[end + 2..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest));
    }
    Ok(pieces)
}

/// Whitespace Jinja's lexer skips between tokens, in ASCII.
const SPACE: [char; 4] = [' ', '\t', '\n', '\r'];

/// The reference a block's inside `inner` holds: a name, then any number
/// of `.key` and `['key']` (or `["key"]`), with whitespace between tokens.
/// A key Jinja would read as an attribute of Ansible's mapping (a method
/// such as `items`, or one of its `_` attributes) or as an index is
/// refused, and so is a subscript with a backslash.
fn reference(inner: &str) -> Result<Reference<'_>, &'static str> {
    const NOT_BARE: &str = "holds more than a variable and its keys";
    let mut rest = inner.trim_start_matches(SPACE);
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let name = &rest[..end];
    if !is_name(name) {
        return Err(NOT_BARE);
    }
    rest = rest[end..].trim_start_matches(SPACE);
    let mut keys = Vec::new();
    while let Some(first) = rest.chars().next() {
        if first == '.' {
            rest = rest[1..].trim_start_matches(SPACE);
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let key = &rest[..end];
            if !is_name(key) {
                return Err(NOT_BARE);
            }
            if key.starts_with('_') || MAPPING_METHODS.contains(&key) {
                return Err("names a method of Ansible's mappings, not a key");
            }
            keys.push(key);
            rest = &rest[end..];
        } else if first == '[' {
            rest = rest[1..].trim_start_matches(SPACE);
            let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'));
            let quote = quote.ok_or(NOT_BARE)?;
            let close = rest[1..].find(quote).ok_or(NOT_BARE)?;
            let key = &rest[1..=close];
            if key.contains('\\') {
                return Err(NOT_BARE);
            }
            // A key is quoted in reasons, which are logged: one a terminal
            // shows as written, of a length a reason can carry.
            if key.len() > MAX_KEY || crate::issue::escape_controls(key) != key {
                return Err("has a key sb won't quote in a reason");
            }
            rest = rest[close + 2..].trim_start_matches(SPACE);
            rest = rest.strip_prefix(']').ok_or(NOT_BARE)?;
            keys.push(key);
        } else {
            return Err(NOT_BARE);
        }
        rest = rest.trim_start_matches(SPACE);
    }
    if is_reserved(name) {
        return Err("names a variable Jinja or Ansible defines");
    }
    Ok(Reference { name, keys })
}

/// The longest subscript key sb reads, in bytes.
const MAX_KEY: usize = 255;

/// The attributes of Ansible's mapping type (`dict` and ansible-core
/// 2.22's `_AnsibleTaggedDict`) that aren't `_`-prefixed: Jinja's
/// `getattr` finds them before a key of the same name.
const MAPPING_METHODS: [&str; 11] = [
    "clear",
    "copy",
    "fromkeys",
    "get",
    "items",
    "keys",
    "pop",
    "popitem",
    "setdefault",
    "update",
    "values",
];

/// Names a bare reference can't mean as a `localhost.yml` key: Jinja's
/// constants and globals
/// (<https://jinja.palletsprojects.com/en/stable/templates/#list-of-global-functions>),
/// and Ansible's special variables and template globals, which outrank
/// host vars
/// (<https://docs.ansible.com/ansible/latest/reference_appendices/special_variables.html>).
const RESERVED: [&str; 29] = [
    "not",
    "true",
    "false",
    "none",
    "True",
    "False",
    "None",
    "range",
    "dict",
    "lipsum",
    "cycler",
    "joiner",
    "namespace",
    "omit",
    "lookup",
    "query",
    "q",
    "now",
    "undef",
    "vars",
    "hostvars",
    "groups",
    "group_names",
    "inventory_hostname",
    "inventory_hostname_short",
    "inventory_dir",
    "inventory_file",
    "playbook_dir",
    "play_hosts",
];

/// Whether `name` is one Jinja or Ansible defines: [`RESERVED`], a role's
/// own (`role_name`, `role_names`, `role_path`), or a fact or setting
/// (`ansible_*`).
fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
        || ["role_name", "role_names", "role_path"].contains(&name)
        || name.starts_with("ansible_")
}

/// Jinja's variable name, in ASCII.
fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests;
