//! bash's descriptions (spec, "Descriptions in bash", decision 13):
//! `name  (description)` entries for a listing, as sb-go's cobra lists
//! show them, written by sb's bash reply (the module `reply`).
//!
//! Why not clap's bash adapter: it writes only each candidate's value
//! (`clap_complete` 4.6.11, `env/shells.rs`, `Bash::write_complete`) and
//! ignores the `COMP_TYPE` it parses; `clap_complete` has no option for
//! bash descriptions. Why not cobra's rule (describe on every call but
//! menu-complete and insert-completions,
//! <https://github.com/spf13/cobra/blob/v1.10.2/bash_completionsV2.go>):
//! an editor that calls completion with `COMP_TYPE` 9 and inserts the
//! reply (ble.sh) put the descriptions into the line.

use clap_complete::engine::CompletionCandidate;
use console::{Alignment, measure_text_width, pad_str};

/// bash's `COMP_TYPE` values that list rather than insert: `?` (63, "for
/// listing completions after successive tabs"), `!` (33, "for listing
/// alternatives on partial word completion", `show-all-if-ambiguous`) and
/// `@` (64, "to list completions if the word is not unmodified",
/// `show-all-if-unmodified`); TAB (9) and `%` (37, menu completion)
/// insert
/// (<https://www.gnu.org/software/bash/manual/html_node/Bash-Variables.html#index-COMP_005fTYPE>).
const LISTING: [&str; 3] = ["63", "33", "64"];

/// The variable sb's bash stub passes `$COLUMNS` in (`quiet_bash`'s
/// sibling patch, `bash_columns`): sb's own, not one of clap's.
pub(crate) const COLUMNS_VAR: &str = "_SB_COMPLETE_COLUMNS";

/// The least room for a description: below it, the names alone (the
/// maintainer, 2026-11-20).
const MIN_DESCRIPTION: usize = 20;

/// The columns a described entry adds to its padded name: two spaces and
/// the parentheses.
const DECORATION: usize = 4;

/// Whether bash's `comp_type` (the stub's `_CLAP_COMPLETE_COMP_TYPE`) is
/// a listing call.
pub(crate) fn listing(comp_type: Option<&str>) -> bool {
    comp_type.is_some_and(|comp_type| LISTING.contains(&comp_type))
}

/// The entries for `candidates` listed in a terminal `columns` wide, each
/// `name  (description)` with the names padded to the longest and the
/// description cut with `…` so the line fits `columns` less one (a line
/// as wide as the terminal can wrap where wrapping isn't deferred); or
/// `None` for the names alone: one candidate, one without help (a tag),
/// or less than [`MIN_DESCRIPTION`] columns left for descriptions.
/// Widths are display columns, as the terminal draws them, through
/// console (`measure_text_width`, `pad_str`,
/// <https://docs.rs/console/0.16.6/console/fn.pad_str.html>, as term-ui's
/// tree pads); the cut is term-ui's [`sb_term_ui::fit`] (console's
/// `truncate_str`).
pub(crate) fn described(candidates: &[CompletionCandidate], columns: usize) -> Option<Vec<String>> {
    if candidates.len() < 2 {
        return None;
    }
    let mut entries = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let help = candidate.get_help()?.to_string();
        let help = help.lines().next().unwrap_or_default().trim().to_owned();
        if help.is_empty() {
            return None;
        }
        entries.push((candidate.get_value().to_string_lossy().into_owned(), help));
    }
    let longest = entries
        .iter()
        .map(|(name, _)| measure_text_width(name))
        .max()
        .unwrap_or_default();
    let room = columns
        .saturating_sub(1)
        .saturating_sub(longest + DECORATION);
    if room < MIN_DESCRIPTION {
        return None;
    }
    let lines = entries
        .iter()
        .map(|(name, help)| {
            let name = pad_str(name, longest, Alignment::Left, None);
            format!("{name}  ({})", sb_term_ui::fit(help, room))
        })
        .collect();
    Some(lines)
}

#[cfg(test)]
mod tests;
