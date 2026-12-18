//! Section headings (term-ui spec, "Tables", section headings): `sb
//! list`'s heading over each repository, shared with `sb bench`'s
//! sections. A name, bold, in its role; hints after it, each in its own
//! role; then a rule across the width. anstyle's own pattern
//! (<https://docs.rs/anstyle/1.0.14/anstyle/struct.Style.html>), as
//! [`crate::style::paint`]: a style rendered before the text and its
//! reset after it.

use std::fmt::Write as _;

use sb_cli_core::theme::{Profile, Role, Theme};

/// A section heading: its name, the hints after it and the rule under
/// it, each in a theme role. Its text is sb's own words, never untrusted
/// input, so it is written as given.
#[derive(Clone, Debug)]
pub struct Heading {
    name: String,
    role: Role,
    hints: Vec<(String, Role)>,
    rule: Role,
}

impl Heading {
    /// A heading of `name`, bold in `role`, its rule in Muted.
    pub fn new(name: impl Into<String>, role: Role) -> Self {
        Heading {
            name: name.into(),
            role,
            hints: Vec::new(),
            rule: Role::Muted,
        }
    }

    /// Add `text` after the name (and any earlier hint), in `role`: its
    /// spacing is the caller's (`"  31 tags"`).
    #[must_use]
    pub fn hint(mut self, text: impl Into<String>, role: Role) -> Self {
        self.hints.push((text.into(), role));
        self
    }

    /// Draw the rule in `role` instead of Muted.
    #[must_use]
    pub fn rule(mut self, role: Role) -> Self {
        self.rule = role;
        self
    }

    /// The heading's two lines, each ending in `\n`: the name and hints,
    /// then a rule `width` wide. In `theme`'s roles, the name bold, when
    /// `colour` is on and the profile isn't `ascii`; otherwise no codes
    /// at all, bold included, and the rule in `-`.
    #[must_use]
    pub fn render(&self, theme: &Theme, colour: bool, width: usize) -> String {
        let styled = colour && theme.profile() != Profile::Ascii;
        let plain = Theme::plain();
        let theme = if styled { theme } else { &plain };
        let name = theme.style(self.role);
        let name = if styled { name.bold() } else { name };
        let mut out = format!("{name}{}{name:#}", self.name);
        for (text, role) in &self.hints {
            let style = theme.style(*role);
            let _ = write!(out, "{style}{text}{style:#}");
        }
        let _ = writeln!(out, "\n{}", rule(theme, self.rule, styled, width));
        out
    }
}

/// A rule `width` wide in `role` (a heading's, or `sb bench`'s footer's),
/// without a line end: `─` in `theme`'s colour when `colour` is on and
/// the profile isn't `ascii`, else `-` with no codes. Its arguments in
/// [`crate::style::paint`]'s order.
#[must_use]
pub fn rule(theme: &Theme, role: Role, colour: bool, width: usize) -> String {
    if colour && theme.profile() != Profile::Ascii {
        let style = theme.style(role);
        format!("{style}{}{style:#}", "─".repeat(width))
    } else {
        "-".repeat(width)
    }
}

#[cfg(test)]
mod tests;
