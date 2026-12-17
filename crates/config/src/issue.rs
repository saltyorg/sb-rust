//! One problem in a config file (config spec, "Issues"):
//! `<file>:<line>:<column>: <key path>: <message>`, sorted by position,
//! control characters escaped (the files are group-writable; cli-core's
//! rule).

use std::fmt;

/// An issue: where (1-based line and column), under which key (dotted,
/// `[n]` for items; empty for the file itself), what, and its kind.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Issue {
    /// The file, relative to the Saltbox root.
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub path: String,
    pub message: String,
    /// What kind of problem it is, for a reader that tells them apart
    /// (`sb announcements check`'s codes); last, so issues sort by
    /// position.
    pub kind: Kind,
}

/// The kinds of issue: what the YAML entry (`parse`) refuses, as
/// Ansible's loader refuses it, or a rule of the file's reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Not YAML Ansible's loader reads: a syntax error, what libyaml
    /// refuses, or a tag (written, or YAML 1.1's for a `=` or `<<` value)
    /// its constructor doesn't know (cli-core's pre-pass).
    Syntax,
    /// A mapping's key repeated.
    DuplicateKey,
    /// The file's root isn't a mapping.
    NotAMapping,
    /// A node Ansible's constructor refuses, as cli-core's pre-pass finds
    /// it: a value its tag, written or YAML 1.1's implicit one, can't
    /// build (`!!int abc`, an impossible date, `!vault 5`), a tag on the
    /// wrong kind of node (a sequence tagged `!!str`), a merge key's value
    /// that isn't a mapping or a list of them, or an `!!omap` item that
    /// isn't a mapping of one key. Announcements report it as `ANN-F004`.
    TagMismatch,
    /// A rule of the file's reader or schema, including yaml.v3's decode
    /// of a value Ansible's loader takes (sb-config's `tree` and the
    /// announcements decoder: "cannot decode !!str `1:30` as a !!int", a
    /// field of the wrong type), which announcements also report as
    /// `ANN-F004`.
    Rule,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}: ", self.file, self.line, self.column)?;
        if !self.path.is_empty() {
            write!(f, "{}: ", escape_controls(&self.path))?;
        }
        f.write_str(&escape_controls(&self.message))
    }
}

/// `text` with what could disturb a terminal escaped (`\u{1b}`, `\n`):
/// control characters and the invisible and direction marks that can
/// reorder a line on screen, as `char::escape_debug` judges them (it
/// passes every other character through unchanged), but not quotes or
/// backslashes, which messages use as they are; so escaping twice changes
/// nothing. (cli-core's escapers keep a combining mark after its base
/// character; this escapes every mark.)
#[must_use]
pub fn escape_controls(text: &str) -> String {
    if text.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '"' | '\'') {
            out.push(c);
        } else {
            out.extend(c.escape_debug());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(line: usize, column: usize, path: &str) -> Issue {
        Issue {
            file: "accounts.yml".into(),
            line,
            column,
            path: path.into(),
            message: "must be a valid email address".into(),
            kind: Kind::Rule,
        }
    }

    #[test]
    fn an_issue_reads_file_line_column_path_message() {
        assert_eq!(
            issue(3, 10, "user.email").to_string(),
            "accounts.yml:3:10: user.email: must be a valid email address"
        );
        assert_eq!(
            issue(1, 1, "").to_string(),
            "accounts.yml:1:1: must be a valid email address"
        );
    }

    /// Keys and messages may hold anything a group-writable file does:
    /// control characters are escaped, the rest kept.
    #[test]
    fn control_characters_are_escaped() {
        let issue = Issue {
            file: "accounts.yml".into(),
            line: 1,
            column: 1,
            path: "\u{1b}[31mred".into(),
            message: "bad \u{7}value `x` 'y' \"z\" \u{202e}rtl \u{200b}gap é".into(),
            kind: Kind::Rule,
        };
        assert_eq!(
            issue.to_string(),
            "accounts.yml:1:1: \\u{1b}[31mred: bad \\u{7}value `x` 'y' \"z\" \\u{202e}rtl \\u{200b}gap é"
        );
    }

    #[test]
    fn issues_sort_by_position() {
        let mut issues = [issue(4, 1, "b"), issue(2, 9, "c"), issue(2, 3, "a")];
        issues.sort();
        let order: Vec<_> = issues.iter().map(|i| (i.line, i.column)).collect();
        assert_eq!(order, [(2, 3), (2, 9), (4, 1)]);
    }
}
