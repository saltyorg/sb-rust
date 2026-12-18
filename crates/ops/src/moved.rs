//! What `sb update` moved, and its closing hint (ops spec, "What moved,
//! and the closing hint"; decisions 36 to 38): after the last step tree,
//! each checkout whose pull finished, its commit range or `already up to
//! date`, the tags the pull added or removed when they were compared,
//! then, after a finished run where a checkout moved, how to apply it.

use std::collections::HashSet;
use std::fmt::Write as _;

use sb_cli_core::exit::escaped;
use sb_cli_core::theme::{Role, Theme};
use sb_term_ui::wrap_line;

use crate::Checkout;

/// The block's width: 80 whatever the terminal's (spec: one layout to
/// read and paste).
const WIDTH: usize = 80;

/// The column the tags start at: `  Removed tags:  `'s width.
const LABEL: usize = 17;

/// The lines a list takes at most before ` and <n> more (sb list)`.
const MOST_LINES: usize = 2;

/// The spaces between a hint's longer command and the descriptions,
/// which start at one column within each hint (the maintainer,
/// 2026-11-18).
const HINT_GAP: usize = 3;

/// The width a checkout's name is padded to: `Saltbox  `.
const NAME: usize = 9;

/// One checkout whose pull finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Moved {
    pub checkout: Checkout,
    /// HEAD before the fetch (a full id).
    pub old: String,
    /// HEAD after it (a full id); `None` when it couldn't be read after
    /// a failed git phase (shown as `unknown`, taken as moved).
    pub new: Option<String>,
    /// The tags the pull added and removed, when the old cache entry was
    /// valid for `old` and the rebuild finished; else `None`.
    pub tags: Option<TagDiff>,
    /// Left as it is (`--skip-git`, or its local changes question
    /// declined; ops decisions 40 and 41): no pull, `old` its HEAD.
    pub left: Option<Left>,
    /// The run ended before the announcements were compared, and this
    /// checkout's file changed in the pull: the commit they are new
    /// since (its comparison record's, else `old`), for the line under
    /// its range that shows them.
    pub uncompared: Option<String>,
}

impl Moved {
    /// Whether its HEAD moved, or may have (`new` unread).
    pub(crate) fn moved(&self) -> bool {
        self.new.as_deref() != Some(self.old.as_str())
    }
}

/// A checkout left as it is: its branch (`HEAD` when detached) and its
/// working tree's changes counted (repo's `local_changes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Left {
    pub branch: String,
    pub changes: usize,
}

/// The tags a pull added and removed, as the user types them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TagDiff {
    /// In the new listing's order.
    pub added: Vec<String>,
    /// In the old listing's order.
    pub removed: Vec<String>,
}

impl TagDiff {
    /// `before` against `after` (each in Ansible's order), the tags
    /// named as `sb install` takes them: Saltbox's as listed, Sandbox's
    /// with `sandbox-`.
    pub(crate) fn between(checkout: Checkout, before: &[String], after: &[String]) -> Self {
        let prefix = match checkout {
            Checkout::Saltbox => "",
            Checkout::Sandbox => "sandbox-",
        };
        let only = |these: &[String], those: &[String]| {
            let those: HashSet<&String> = those.iter().collect();
            these
                .iter()
                .filter(|tag| !those.contains(tag))
                .map(|tag| format!("{prefix}{tag}"))
                .collect()
        };
        Self {
            added: only(after, before),
            removed: only(before, after),
        }
    }

    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// The block for `moved` (Saltbox's first, as update pulls them), in
/// `theme`'s roles, and the hint when `finished` (the run ended well)
/// and a checkout moved: a blank line, the block, then a blank line and
/// the hint. Nothing when no pull finished.
pub(crate) fn render(moved: &[Moved], finished: bool, theme: &Theme) -> String {
    if moved.is_empty() {
        return String::new();
    }
    let muted = theme.style(Role::Muted);
    let mut out = String::from("\n");
    for one in moved {
        let name = one.checkout.name();
        let old = short(&one.old);
        let new = one.new.as_deref().map_or_else(|| UNKNOWN.to_owned(), short);
        if let Some(left) = &one.left {
            let branch = if left.branch == "HEAD" {
                "detached HEAD".to_owned()
            } else {
                escaped(&left.branch)
            };
            let changes = match left.changes {
                0 => "no local changes".to_owned(),
                n => sb_repo::counted(n, "local change"),
            };
            let _ = writeln!(
                out,
                "{name:<NAME$}left as is ({muted}{old}{muted:#}, {branch}, {changes})"
            );
            continue;
        }
        if !one.moved() {
            let _ = writeln!(
                out,
                "{name:<NAME$}already up to date ({muted}{new}{muted:#})"
            );
            continue;
        }
        let _ = write!(out, "{name:<NAME$}{muted}{old} → {new}{muted:#}");
        match &one.tags {
            Some(diff) if diff.is_empty() => out.push_str(", no tag changes\n"),
            Some(diff) => {
                out.push('\n');
                for (label, tags, role) in [
                    ("New tags:", &diff.added, Role::Ok),
                    ("Removed tags:", &diff.removed, Role::Warn),
                ] {
                    if !tags.is_empty() {
                        out.push_str(&list(label, tags, role, theme));
                    }
                }
            }
            None => out.push('\n'),
        }
        // The command on a line of its own, inside the block's 80
        // columns.
        if let Some(since) = &one.uncompared {
            let _ = writeln!(
                out,
                "  {UNCOMPARED}; to see them:\n    {code}{}{code:#}",
                preview_since(one.checkout, &short(since)),
                code = theme.style(Role::Code)
            );
        }
    }
    if finished {
        out.push_str(&hint(moved, theme));
    }
    out
}

/// What a range shows for a HEAD that couldn't be read after a failed
/// git phase.
const UNKNOWN: &str = "unknown";

/// The line's start under a moved checkout whose announcements weren't
/// compared.
pub(crate) const UNCOMPARED: &str = "Announcements not compared";

/// The command that shows `checkout`'s announcements new since the
/// commit `since`: `sb announcements preview` for that repository alone,
/// since the other checkout's commit is another.
pub(crate) fn preview_since(checkout: Checkout, since: &str) -> String {
    format!(
        "sb announcements preview --repo {} --since {since}",
        checkout.repo_flag()
    )
}

/// A commit's id as sb shows it: its first 7 characters.
pub(crate) fn short(id: &str) -> String {
    id.chars().take(7).collect()
}

/// `  <label>` then `tags` (escaped: Ansible's output) joined with `, `
/// in `role`, wrapped at words to [`WIDTH`] under the label (term-ui's
/// `wrap_line`, the tree's), and capped at [`MOST_LINES`]: when the whole
/// list needs more, as many tags as fit, then ` and <n> more (sb list)`.
/// Why not tabled's `Truncate::suffix`
/// (<https://docs.rs/tabled/0.22.0/tabled/settings/width/struct.Truncate.html#method.suffix>):
/// it cuts at a width, in the middle of a tag, with a fixed suffix, where
/// the cap keeps whole tags and counts the rest; no dependency fits a
/// list by its items. The search wraps the list again for each tag it
/// drops: a few hundred tags at most, once per run.
fn list(label: &str, tags: &[String], role: Role, theme: &Theme) -> String {
    let (style, code) = (theme.style(role), theme.style(Role::Code));
    let shown: Vec<String> = tags.iter().map(|tag| escaped(tag)).collect();
    let lines = |count: usize| {
        let mut text = format!("{style}{}{style:#}", shown[..count].join(", "));
        if count < shown.len() {
            let more = shown.len() - count;
            let _ = write!(text, " and {more} more ({code}sb list{code:#})");
        }
        wrap_line(&text, WIDTH - LABEL, true)
    };
    let mut count = shown.len();
    let mut wrapped = lines(count);
    while wrapped.len() > MOST_LINES && count > 1 {
        count -= 1;
        wrapped = lines(count);
    }
    let mut out = String::new();
    for (at, line) in wrapped.iter().enumerate() {
        let lead = if at == 0 {
            format!("  {label}")
        } else {
            String::new()
        };
        let _ = writeln!(out, "{lead:<LABEL$}{line}");
    }
    out
}

/// The closing hint after a blank line: Saltbox's (hint H2) when Saltbox
/// moved, Sandbox's when only Sandbox did, else nothing; the commands
/// in Code.
fn hint(moved: &[Moved], theme: &Theme) -> String {
    let moved_one = |checkout| {
        moved
            .iter()
            .any(|one| one.checkout == checkout && one.moved())
    };
    let (heading, commands): (&str, [(&str, &str); 2]) = if moved_one(Checkout::Saltbox) {
        (
            "Saltbox's files are updated; your server and apps are not yet. To apply it:",
            [
                (
                    "sb install saltbox",
                    "your main tag (or mediabox, feederbox, core)",
                ),
                (
                    "sb install core,<apps>",
                    "the minimum: core plus the apps you run",
                ),
            ],
        )
    } else if moved_one(Checkout::Sandbox) {
        (
            "Sandbox's files are updated; your Sandbox apps are not yet. To apply it:",
            [
                ("sb install sandbox-<app>", "each Sandbox app you run"),
                (
                    "sb install sandbox-roles",
                    "the apps you list in sandbox_roles",
                ),
            ],
        )
    } else {
        return String::new();
    };
    let code = theme.style(Role::Code);
    let widest = commands
        .iter()
        .map(|(command, _)| command.len())
        .max()
        .unwrap_or(0);
    let mut out = format!("\n{heading}\n");
    for (command, what) in commands {
        let pad = widest + HINT_GAP - command.len();
        let _ = writeln!(out, "  {code}{command}{code:#}{:pad$}{what}", "");
    }
    out
}

#[cfg(test)]
mod tests;
