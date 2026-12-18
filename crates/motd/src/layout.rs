//! The key/value writer (motd spec, Command flow step 7; sb-go's
//! `displayMotd`, `cmd/motd.go:202-339`): empty values hidden, keys padded
//! to the longest shown key plus 2 in the label colour, continuation lines
//! indented to the value column, one blank line at the end.
//!
//! Why not tabled or term-ui's `Table`: sb-go pads only the key and
//! writes each value line as it is, colour codes included; a table gives
//! every cell its column's width and its own separators, so the bytes
//! would no longer be sb-go's.

/// The lines for `results` (keys and values, in display order), keys
/// painted by `label`.
#[must_use]
pub fn render(results: &[(&str, String)], label: impl Fn(&str) -> String) -> String {
    let shown: Vec<(&str, &str)> = results
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    let width = shown.iter().map(|(key, _)| key.len()).max().unwrap_or(0) + 2;
    let mut out = String::new();
    for (key, value) in shown {
        let mut lines = value.split('\n');
        let first = lines.next().unwrap_or_default();
        out.push_str(&label(key));
        out.push_str(&" ".repeat(width - key.len()));
        out.push_str(first);
        out.push('\n');
        for line in lines {
            out.push_str(&" ".repeat(width));
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests;
