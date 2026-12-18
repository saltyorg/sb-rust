//! Secrets out of text (spec: "Secrets in output"): every `secret`
//! argument and `secret_env` value, empty ones ignored, replaced by
//! cli-core's placeholder before anything is shown or logged. Matching is
//! aho-corasick's overlapping search
//! (<https://docs.rs/aho-corasick/1.1.5/aho_corasick/struct.AhoCorasick.html#method.find_overlapping_iter>),
//! so a secret inside another, or two overlapping in the text, leave no
//! part of either. Why not `AhoCorasick::replace_all`: it replaces
//! non-overlapping matches only, so the end of an overlapping secret
//! would show. Why not one `str::replace` per secret: the same, and a
//! shorter secret replaced first can cut a longer one apart.

use aho_corasick::AhoCorasick;
use sb_cli_core::log::WITHHELD;

/// The shortest line of a multi-line secret masked on its own.
const MIN_PIECE: usize = 4;

/// The secrets of one command, ready to take out of its text.
#[derive(Debug)]
pub(crate) struct Mask {
    longest: usize,
    search: Search,
}

#[derive(Debug)]
enum Search {
    /// No secrets: text passes unchanged.
    Nothing,
    Secrets(AhoCorasick),
    /// The searcher couldn't be built (aho-corasick's size limits): every
    /// text is withheld whole rather than shown unmasked.
    Unbuilt,
}

impl Mask {
    /// A mask for `secrets`; empty ones are ignored (they would match
    /// everywhere). A secret with a newline (a credential read from a file,
    /// a multi-line key) is masked whole and also line by line, or it would
    /// never match output split at newlines (stream's lines) or printed
    /// without its trailing newline. A line of it shorter than
    /// [`MIN_PIECE`] once trimmed (a JSON value's `{` and `}`) isn't masked
    /// on its own: it would turn every such character in the output into
    /// the placeholder, corrupting what callers read, and a fragment that
    /// short gives nothing of the secret away.
    pub(crate) fn new<'a>(secrets: impl IntoIterator<Item = &'a str>) -> Self {
        let secrets: Vec<&str> = secrets
            .into_iter()
            .flat_map(|secret| {
                let lines = secret
                    .contains('\n')
                    .then(|| {
                        secret
                            .lines()
                            .map(str::trim)
                            .filter(|l| l.len() >= MIN_PIECE)
                    })
                    .into_iter()
                    .flatten();
                // Whole, without trailing newlines, so the output's own
                // line ends stay.
                std::iter::once(secret.trim_end_matches(['\n', '\r'])).chain(lines)
            })
            .filter(|s| !s.trim().is_empty())
            .collect();
        let longest = secrets.iter().map(|s| s.len()).max().unwrap_or(0);
        let search = if secrets.is_empty() {
            Search::Nothing
        } else {
            AhoCorasick::new(&secrets).map_or(Search::Unbuilt, Search::Secrets)
        };
        Self { longest, search }
    }

    /// The longest secret's length in bytes: how far a cut can reach into
    /// one (see the output caps).
    pub(crate) fn longest(&self) -> usize {
        self.longest
    }

    /// The `keep` part of `window` with every secret replaced by the
    /// placeholder: each stretch that matches overlap one placeholder,
    /// matches only next to each other one each; a secret crossing an edge
    /// of `keep` becomes the placeholder.
    /// For output cut at a cap: the window reaches [`Mask::longest`]
    /// bytes past the cut, so every secret touching the kept part is whole
    /// in it.
    pub(crate) fn bytes(&self, window: &[u8], keep: std::ops::Range<usize>) -> Vec<u8> {
        let searcher = match &self.search {
            Search::Nothing => return window[keep].to_vec(),
            Search::Unbuilt => return WITHHELD.as_bytes().to_vec(),
            Search::Secrets(searcher) => searcher,
        };
        // https://docs.rs/aho-corasick/1.1.5/aho_corasick/struct.AhoCorasick.html#method.is_match
        if !searcher.is_match(window) {
            return window[keep].to_vec();
        }
        let mut found: Vec<(usize, usize)> = searcher
            .find_overlapping_iter(window)
            .map(|m| (m.start(), m.end()))
            .collect();
        found.sort_unstable();
        let mut stretches: Vec<(usize, usize)> = Vec::new();
        for (start, end) in found {
            match stretches.last_mut() {
                Some((_, last)) if start < *last => *last = (*last).max(end),
                _ => stretches.push((start, end)),
            }
        }
        let mut masked = Vec::with_capacity(keep.len());
        let mut shown = keep.start;
        for (from, to) in stretches {
            if to <= keep.start {
                continue;
            }
            if from >= keep.end {
                break;
            }
            masked.extend_from_slice(&window[shown..from.max(shown)]);
            masked.extend_from_slice(WITHHELD.as_bytes());
            shown = to.min(keep.end);
        }
        masked.extend_from_slice(&window[shown..keep.end]);
        masked
    }
}

#[cfg(test)]
mod tests;
