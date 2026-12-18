//! Text sb didn't write, made safe to show (motd decision 24).

use sb_term_ui::DisplayText;

/// `bytes` as one line safe to draw (term-ui's `DisplayText`, colour
/// dropped): its first line, trimmed.
#[must_use]
pub(crate) fn one_line(bytes: &[u8]) -> String {
    DisplayText::from_bytes(bytes, false)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// `bytes`' first line safe to draw (colour dropped), not trimmed: text
/// sb-go shows as it came (an instance's name, `SABnzbd`'s fields).
#[must_use]
pub(crate) fn first_line(bytes: &[u8]) -> String {
    DisplayText::from_bytes(bytes, false)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// `text` cut to sb-config's limit for remote text
/// (`sb_config::http::MAX_TEXT` characters), with `…` when cut.
#[must_use]
pub(crate) fn capped(text: &str) -> String {
    match text.char_indices().nth(sb_config::http::MAX_TEXT) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// `parts` joined and cut as [`capped`] cuts their text, each part marked
/// `true` painted with `paint` after the cut: the line shows the same
/// characters with colour as without, and no escape is cut in two or left
/// open. Why not console's `truncate_str`, which cuts painted text
/// (<https://docs.rs/console/0.16.8/console/fn.truncate_str.html>): it
/// counts terminal columns and fits its tail inside the width, where the
/// limit counts characters and `…` goes after them.
#[must_use]
pub(crate) fn capped_painted(parts: &[(&str, bool)], paint: impl Fn(&str) -> String) -> String {
    let mut left = sb_config::http::MAX_TEXT;
    let mut out = String::new();
    for &(text, painted) in parts {
        let cut = text.char_indices().nth(left).map(|(at, _)| at);
        let kept = &text[..cut.unwrap_or(text.len())];
        if !kept.is_empty() {
            if painted {
                out.push_str(&paint(kept));
            } else {
                out.push_str(kept);
            }
        }
        if cut.is_some() {
            out.push('…');
            return out;
        }
        left -= kept.chars().count();
    }
    out
}

/// `bytes` as lines safe to draw (colour dropped), the whole text
/// trimmed first, as sb-go trims a child's output
/// (`motd/utils.go`, `ExecCommand`).
#[must_use]
pub(crate) fn block(bytes: &[u8]) -> String {
    DisplayText::from_bytes(bytes.trim_ascii(), false)
        .as_str()
        .trim()
        .to_string()
}

/// Whether `err` is a permission error: EACCES or EPERM, by errno first
/// (std maps both to `PermissionDenied` today, but doesn't document the
/// mapping as stable).
pub(crate) fn is_denial(err: &std::io::Error) -> bool {
    let errno = err.raw_os_error();
    errno == Some(rustix::io::Errno::ACCESS.raw_os_error())
        || errno == Some(rustix::io::Errno::PERM.raw_os_error())
        || err.kind() == std::io::ErrorKind::PermissionDenied
}

#[cfg(test)]
mod tests;
