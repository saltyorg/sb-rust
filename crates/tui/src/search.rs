//! The viewer's search (tui spec, "Search"; decided.md A-Q5): smart-case
//! substring matches over the plain text the screen shows, and their
//! highlight across a line's styled spans.
//!
//! Why not `regex` (with `(?i)` for the caseless case): the spec leaves
//! regex search for later, as a toggle, and rejects the crate for now
//! (Tech Stack, "Rejected"). Caseless matching is std's `char::to_lowercase`
//! (<https://doc.rust-lang.org/std/primitive.char.html#method.to_lowercase>),
//! with each lowered byte mapped back to the character it came from, so a
//! match is a range of the text as shown even where lowering changes a
//! character's length.

use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::{Line as TextLine, Span};

/// A pre-compiled smart-case search query: computes case-sensitivity and the
/// lowered form once instead of per log line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    raw: String,
    case_sensitive: bool,
    lowered: String,
    ascii_lowered: bool,
}

impl Default for Query {
    fn default() -> Self {
        Self::new("")
    }
}

impl Query {
    pub(crate) fn new(query: &str) -> Self {
        let case_sensitive = query.chars().any(char::is_uppercase);
        let lowered = if case_sensitive {
            String::new()
        } else {
            query.to_lowercase()
        };
        let ascii_lowered = lowered.is_ascii();
        Self {
            raw: query.to_owned(),
            case_sensitive,
            lowered,
            ascii_lowered,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    /// Count non-overlapping matches of this query in `plain` without
    /// allocating a `Vec<Range<usize>>` (and with zero heap allocations on
    /// ASCII lines).
    pub(crate) fn count(&self, plain: &str) -> usize {
        if self.raw.is_empty() {
            return 0;
        }
        if self.case_sensitive {
            return plain.match_indices(&self.raw).count();
        }
        if plain.is_ascii() {
            if !self.ascii_lowered {
                return 0;
            }
            return count_ascii_caseless(plain.as_bytes(), self.lowered.as_bytes());
        }
        // Non-ASCII line: lower once without building the byte-offset map
        // (every match in `lowered` corresponds to one match in `plain`).
        let mut lowered = String::with_capacity(plain.len());
        for c in plain.chars() {
            for lower in c.to_lowercase() {
                lowered.push(lower);
            }
        }
        lowered.match_indices(&self.lowered).count()
    }
}

/// Non-overlapping ASCII case-insensitive substring count with zero
/// allocations. Caller guarantees both slices are ASCII and `lower_needle` is
/// non-empty and already ASCII-lowercased.
///
/// Why not `aho-corasick` (`AhoCorasickBuilder::ascii_case_insensitive`,
/// <https://docs.rs/aho-corasick/1.1.5/aho_corasick/struct.AhoCorasickBuilder.html#method.ascii_case_insensitive>)
/// or `memchr::memchr2` (<https://docs.rs/memchr/2.8.3/memchr/fn.memchr2.html>):
/// `aho-corasick` constructs an NFA/DFA automaton and returns a fallible
/// `BuildError` for single-pattern interactive queries, and neither crate is a
/// direct dependency of `sb-tui`; this 20-line std `eq_ignore_ascii_case` loop
/// is infallible and zero-allocation.
fn count_ascii_caseless(haystack: &[u8], lower_needle: &[u8]) -> usize {
    let nlen = lower_needle.len();
    if nlen > haystack.len() {
        return 0;
    }
    let first = lower_needle[0];
    let first_upper = first.to_ascii_uppercase();
    let rest = &lower_needle[1..];
    let last = haystack.len() - nlen;
    let mut count = 0;
    let mut i = 0;
    while i <= last {
        let b = haystack[i];
        if (b == first || b == first_upper) && haystack[i + 1..i + nlen].eq_ignore_ascii_case(rest)
        {
            count += 1;
            i += nlen;
        } else {
            i += 1;
        }
    }
    count
}

/// Smart case (decided.md A-Q5): a query with an upper-case letter is
/// matched exactly, any other ignoring case. `plain` is what the screen
/// shows (`DisplayText` with colour off). The matches are byte ranges of
/// `plain`, left to right, not overlapping; an empty query has none.
pub(crate) fn matches(plain: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if query.chars().any(char::is_uppercase) {
        plain
            .match_indices(query)
            .map(|(at, m)| at..at + m.len())
            .collect()
    } else {
        caseless_matches(plain, query)
    }
}

/// `query` in `plain` ignoring case. ASCII text, most log lines, lowers
/// byte for byte (std's `str::to_ascii_lowercase`, which is what
/// `char::to_lowercase` gives an ASCII character), so a match in its
/// lowered copy is the same range of `plain` and no map is built: the
/// map cost a whole-log search a third of its matching (perf round 3).
/// Other text takes [`mapped_matches`].
fn caseless_matches(plain: &str, query: &str) -> Vec<Range<usize>> {
    if !plain.is_ascii() {
        return mapped_matches(plain, query);
    }
    let query = query.to_lowercase();
    plain
        .to_ascii_lowercase()
        .match_indices(&query)
        .map(|(at, m)| at..at + m.len())
        .collect()
}

/// `query` in `plain` ignoring case: `plain` lowered with, for each
/// lowered byte, where the character it came from starts in `plain`.
fn mapped_matches(plain: &str, query: &str) -> Vec<Range<usize>> {
    let mut lowered = String::with_capacity(plain.len());
    let mut from: Vec<usize> = Vec::with_capacity(plain.len());
    for (at, c) in plain.char_indices() {
        for lower in c.to_lowercase() {
            lowered.push(lower);
            from.resize(lowered.len(), at);
        }
    }
    let end_of = |at: usize| at + plain[at..].chars().next().map_or(0, char::len_utf8);
    let query = query.to_lowercase();
    lowered
        .match_indices(&query)
        .map(|(at, m)| from[at]..end_of(from[at + m.len() - 1]))
        .collect()
}

/// `line` with every match of `query` in its text patched with `hit`
/// (`Format::hit`): spans are split at the matches' edges, so a match
/// across styled spans is highlighted whole and each piece keeps its own
/// style beneath the hit's. Why not ratatui's `Line::patch_style` or
/// `Span::patch_style`
/// (<https://docs.rs/ratatui/0.30.2/ratatui/text/struct.Span.html#method.patch_style>):
/// they patch a whole line or span; ratatui has no styling by range, so
/// the spans are split here first.
pub(crate) fn highlight(line: &mut TextLine<'static>, query: &str, hit: Style) {
    let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let found = matches(&plain, query);
    if found.is_empty() {
        return;
    }
    // The matches are in order and don't overlap: one pass over the
    // spans and the matches together.
    let mut spans = Vec::with_capacity(line.spans.len() + 2 * found.len());
    let mut next = found.iter().peekable();
    let mut start = 0;
    for span in std::mem::take(&mut line.spans) {
        let end = start + span.content.len();
        let mut from = start;
        while from < end {
            while next.peek().is_some_and(|m| m.end <= from) {
                next.next();
            }
            let (to, inside) = match next.peek() {
                Some(m) if m.start <= from => (m.end.min(end), true),
                Some(m) => (m.start.min(end), false),
                None => (end, false),
            };
            let style = if inside {
                span.style.patch(hit)
            } else {
                span.style
            };
            spans.push(Span::styled(
                span.content[from - start..to - start].to_owned(),
                style,
            ));
            from = to;
        }
        start = end;
    }
    line.spans = spans;
}

#[cfg(test)]
mod tests;
