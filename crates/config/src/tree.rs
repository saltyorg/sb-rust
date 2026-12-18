//! A parsed config file as the rules see it: every scalar resolved as
//! sb-go's yaml.v3 decodes it into Go's `interface{}`, every node and key
//! with its 1-based position. A scalar whose tag doesn't fit its text
//! fails the file there, as yaml.v3's decode does.

use std::fmt::Write as _;

use saphyr::{MarkedYamlOwned, YamlDataOwned};

use crate::issue::Issue;
use crate::scalar::{Value, resolve};

/// A value in the file, with where it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub line: usize,
    pub column: usize,
    pub data: Data,
    /// A scalar's text as written (its quotes taken off), kept when it
    /// resolved to something other than a string or null (`0123`,
    /// `true`, `1.50`): what yaml.v3 puts in a Go `string` field. None
    /// otherwise, and for a collection.
    pub source: Option<String>,
}

/// A mapping (its keys in file order), a sequence or a scalar.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Mapping(Vec<(Key, Node)>),
    Sequence(Vec<Node>),
    Scalar(Value),
}

/// A mapping key: its text, and where it starts. (yaml.v3 decodes the
/// root's keys into Go strings this way; deeper mappings with other keys
/// sb-go skips, while sb checks them by their text: a listed difference.)
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub text: String,
    pub line: usize,
    pub column: usize,
}

impl Node {
    /// The key and value under `key`, when this is a mapping holding it.
    #[must_use]
    pub fn entry(&self, key: &str) -> Option<(&Key, &Node)> {
        match &self.data {
            Data::Mapping(entries) => entries
                .iter()
                .find(|(k, _)| k.text == key)
                .map(|(k, v)| (k, v)),
            _ => None,
        }
    }

    /// The value under `key`, when this is a mapping holding it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.entry(key).map(|(_, value)| value)
    }

    /// The scalar as yaml.v3 decodes it into a Go `string` field
    /// (go.yaml.in yaml v3.0.5, `decode.go`, `scalar`): a string as it
    /// is, any other scalar as its text as written (`password: 0123`
    /// reads `0123`, not the int 83); none for null or a collection.
    #[must_use]
    pub fn go_string(&self) -> Option<&str> {
        match &self.data {
            Data::Scalar(Value::Str(text)) => Some(text),
            Data::Scalar(Value::Null) | Data::Mapping(_) | Data::Sequence(_) => None,
            Data::Scalar(_) => self.source.as_deref(),
        }
    }

    /// Null or an empty string: sb-go's `isEmptyValue`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(&self.data, Data::Scalar(Value::Null))
            || matches!(&self.data, Data::Scalar(Value::Str(text)) if text.is_empty())
    }
}

/// `root`, a parsed file shown as `file`, resolved; or every scalar whose
/// tag doesn't fit its text, each an issue, which never shows the value of
/// a path `secret` names (`rules::secret_paths`).
///
/// # Errors
///
/// The issues above.
pub fn build(
    file: &str,
    root: &MarkedYamlOwned,
    secret: &dyn Fn(&str) -> bool,
) -> Result<Node, Vec<Issue>> {
    let mut issues = Vec::new();
    let node = convert(file, root, &mut String::new(), secret, false, &mut issues);
    if issues.is_empty() {
        Ok(node)
    } else {
        issues.sort();
        Err(issues)
    }
}

/// A whole file's tree, handed to a caller (`run::check_file`) that may
/// keep it on any stack. A file is nested up to `yaml::MAX_DEPTH` levels,
/// and `Node`'s own drop recurses once per level, more than a tokio
/// worker's stack holds; this drops it level by level from a list on the
/// heap instead, so its depth costs no stack. Its debug output names no
/// value (secrets) and doesn't recurse. Only its own drop is flat: read
/// it by known paths, and only when its file has no issues; a clone of a
/// subtree or a recursive walk still costs a frame per level.
pub struct Tree(Node);

impl Tree {
    /// `root`, to be dropped level by level.
    #[must_use]
    pub fn new(root: Node) -> Self {
        Self(root)
    }
}

impl std::ops::Deref for Tree {
    type Target = Node;

    fn deref(&self) -> &Node {
        &self.0
    }
}

impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tree")
            .field("line", &self.0.line)
            .field("column", &self.0.column)
            .finish_non_exhaustive()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let mut pending = vec![std::mem::replace(
            &mut self.0.data,
            Data::Scalar(Value::Null),
        )];
        // Each collection's children are moved out before it is dropped,
        // so no drop below goes more than one level down.
        while let Some(data) = pending.pop() {
            match data {
                Data::Mapping(entries) => {
                    pending.extend(entries.into_iter().map(|(_, node)| node.data));
                }
                Data::Sequence(items) => pending.extend(items.into_iter().map(|node| node.data)),
                Data::Scalar(_) => {}
            }
        }
    }
}

/// `node` without a tag on a collection: saphyr keeps a tagged
/// mapping or sequence as `Tagged`; yaml.v3 decodes the collection itself.
fn untagged(node: &MarkedYamlOwned) -> &MarkedYamlOwned {
    match &node.data {
        YamlDataOwned::Tagged(_, inner) => untagged(inner),
        _ => node,
    }
}

/// `node` at key path `path`, its tag errors added to `issues`. Each child
/// adds its segment to `path` and takes it off again, so a tree's paths
/// take its depth in memory, not its depth squared.
fn convert(
    file: &str,
    node: &MarkedYamlOwned,
    path: &mut String,
    secret: &dyn Fn(&str) -> bool,
    under_secret: bool,
    issues: &mut Vec<Issue>,
) -> Node {
    // Everything under a secret key is secret too.
    let hidden = under_secret || secret(path);
    let (line, column) = (node.span.start.line(), node.span.start.col() + 1);
    let mut source = None;
    let data = match &untagged(node).data {
        YamlDataOwned::Mapping(map) => Data::Mapping(
            map.iter()
                .map(|(key, value)| {
                    let text = match &untagged(key).data {
                        YamlDataOwned::Representation(text, ..) => text.clone(),
                        other => {
                            // The loader leaves a mapping or a sequence here.
                            let kind = if matches!(other, YamlDataOwned::Sequence(_)) {
                                "a sequence"
                            } else {
                                "a mapping"
                            };
                            issues.push(Issue {
                                file: file.to_string(),
                                line: key.span.start.line(),
                                column: key.span.start.col() + 1,
                                path: path.clone(),
                                message: format!("a key must be a scalar, not {kind}"),
                                kind: crate::issue::Kind::Rule,
                            });
                            "<key>".to_string()
                        }
                    };
                    let parent = path.len();
                    if parent > 0 {
                        path.push('.');
                    }
                    path.push_str(&text);
                    let key = Key {
                        text,
                        line: key.span.start.line(),
                        column: key.span.start.col() + 1,
                    };
                    let child = convert(file, value, path, secret, hidden, issues);
                    path.truncate(parent);
                    (key, child)
                })
                .collect(),
        ),
        YamlDataOwned::Sequence(items) => Data::Sequence(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let parent = path.len();
                    let _ = write!(path, "[{index}]");
                    let child = convert(file, item, path, secret, hidden, issues);
                    path.truncate(parent);
                    child
                })
                .collect(),
        ),
        YamlDataOwned::Representation(text, style, tag) => {
            match resolve(text, *style, tag.as_ref()) {
                Ok(value) => {
                    if !matches!(value, Value::Str(_) | Value::Null) {
                        source = Some(text.clone());
                    }
                    Data::Scalar(value)
                }
                Err(message) => {
                    // yaml.v3's message quotes the text: not a secret's.
                    let message = if hidden {
                        message.replacen(
                            &format!("`{text}`"),
                            &format!("`{}`", crate::secret::REDACTED),
                            1,
                        )
                    } else {
                        message
                    };
                    issues.push(Issue {
                        file: file.to_string(),
                        line,
                        column,
                        path: path.clone(),
                        message,
                        kind: crate::issue::Kind::Rule,
                    });
                    Data::Scalar(Value::Null)
                }
            }
        }
        // `early_parse(false)` keeps every scalar a representation, and the
        // loader resolves aliases and drops bad values as errors (parse).
        _ => Data::Scalar(Value::Null),
    };
    Node {
        line,
        column,
        data,
        source,
    }
}

#[cfg(test)]
mod tests;
