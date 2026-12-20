//! The tag completer for `sb install` (completion spec, "Tags for `sb
//! install`"): sb-go's rules (`cmd/tag_completion.go`), over the tag cache
//! `ansible` writes. Pressing Tab reads the cache, and the inventory when
//! the word can begin a Sandbox tag, and nothing else: no playbook runs and
//! nothing is written.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use sb_ansible::{Repo, TagCache};
use sb_cli_core::config;

/// The command whose positional the completer serves.
pub const INSTALL: &str = "install";
/// That positional's id (`sb_ansible::InstallArgs::tags`).
pub const TAGS: &str = "tags";
/// The prefix that routes a tag to Sandbox (`sb install`'s routing).
const SANDBOX: &str = "sandbox-";

/// The completer for `install`'s tags, for clap's
/// `Arg::add` (<https://docs.rs/clap_complete/4.6.11/clap_complete/engine/struct.ArgValueCompleter.html>;
/// `unstable-dynamic`, pinned exactly: ADR-001). `command` builds the
/// tree it completes, without the completer: the earlier words are parsed
/// with it.
#[must_use]
pub fn completer(command: fn() -> clap::Command) -> ArgValueCompleter {
    ArgValueCompleter::new(move |current: &OsStr| {
        // A word that isn't UTF-8 can't start any tag.
        let Some(current) = current.to_str() else {
            return Vec::new();
        };
        let Some((_, typed)) = split(current) else {
            return Vec::new();
        };
        let Some(words) = request_words() else {
            return Vec::new();
        };
        let earlier = earlier_tags(command, &words);
        let root = config::saltbox_dir(std::env::var_os("SB_SALTBOX_DIR"));
        let sandbox = || {
            config::sandbox_dir_or(std::env::var_os("SB_SANDBOX_DIR"), || {
                config::appdata_path(&config::inventory_path(&root))
            })
        };
        candidates(&cached(&root, typed, sandbox), &earlier, current)
            .into_iter()
            .map(candidate)
            .collect()
    })
}

/// The group every tag candidate is in. sb's reply never shows a group
/// (`reply`, which sorts the candidates by value).
const GROUP: &str = "tags";

/// `tag` as a candidate in [`GROUP`]: clap's engine gives a candidate
/// without a group the argument's display text, formatted anew for each
/// one (`clap_complete` 4.6.11 `engine/complete.rs`, `complete_arg_value`;
/// <https://docs.rs/clap_complete/4.6.11/clap_complete/engine/struct.CompletionCandidate.html#method.tag>),
/// about 3,000 instructions a tag.
fn candidate(tag: String) -> CompletionCandidate {
    CompletionCandidate::new(tag).tag(Some(GROUP.into()))
}

/// This request's earlier words ([`earlier_words`] of sb's own arguments,
/// up to `_CLAP_COMPLETE_INDEX`); `None` when the word being completed is
/// a value bash split off ([`split_off_value`]), which gets no candidates.
pub(crate) fn request_words() -> Option<Vec<OsString>> {
    let index = std::env::var("_CLAP_COMPLETE_INDEX")
        .ok()
        .and_then(|index| index.parse().ok());
    let words = earlier_words(std::env::args_os(), index);
    (!split_off_value(&words)).then_some(words)
}

/// The words of the command line before the one being completed: the
/// arguments after the first `--` in sb's own (clap's stubs call
/// `sb -- <words>`, as `CompleteEnv` reads them), up to `index`, the
/// current word's position (`_CLAP_COMPLETE_INDEX`, which the bash and
/// zsh stubs set). Fish's stub sets none and passes the words up to the
/// cursor, the current one last (`clap_complete` 4.6.11, `env/shells.rs`).
/// `UNVERIFIED` against clap's docs (`ValueCompleter` gets only the
/// current word); checked in each shell by tests/shells.sh.
fn earlier_words(args: impl IntoIterator<Item = OsString>, index: Option<usize>) -> Vec<OsString> {
    let mut words: Vec<OsString> = args
        .into_iter()
        .skip_while(|arg| arg != "--")
        .skip(1)
        .collect();
    let index = index.unwrap_or(words.len().saturating_sub(1));
    words.truncate(index);
    words
}

/// Whether the word being completed is a flag's value that bash split
/// off at its `=`: the word before it is `=` (bash breaks words at `=`,
/// `COMP_WORDBREAKS`, and clap's bash stub passes `COMP_WORDS` as they
/// are), which clap's engine would take for a tag. No tag is `=`.
/// Found by tests/shells.sh (`--extra-vars=so`, sb-go's case).
fn split_off_value(words: &[OsString]) -> bool {
    words.last().is_some_and(|word| word == "=")
}

/// The tags given in `words` (sb and its arguments), as the real parse
/// reads them: clap's own parse of `command`, errors ignored
/// (<https://docs.rs/clap/4.6.7/clap/struct.Command.html#method.ignore_errors>),
/// so a flag's value (`-e sonarr`) is never taken for a tag, as sb-go's
/// cobra parse doesn't. Each word is unquoted first, as the shell will
/// pass it to sb: bash's and zsh's stubs pass the words as typed
/// (`"plex"`), fish's already unquoted (tests/shells.sh). Nothing when
/// the words aren't `install`'s, and no tree built when they are at most
/// sb and its command (`sb install <Tab>`), which leaves no word for a tag.
fn earlier_tags(command: fn() -> clap::Command, words: &[OsString]) -> Vec<String> {
    if words.len() <= 2 {
        return Vec::new();
    }
    parsed(command, words)
        .as_ref()
        .and_then(|matches| matches.subcommand_matches(INSTALL))
        .and_then(|install| install.try_get_many::<String>(TAGS).ok().flatten())
        .map_or_default(|tags| tags.cloned().collect())
}

/// `words` (sb and its arguments) parsed by `command` as the real parse
/// reads them, each `=` joined again ([`rejoined`]) and each word
/// unquoted ([`unquoted`]), errors ignored
/// (<https://docs.rs/clap/4.6.7/clap/struct.Command.html#method.ignore_errors>);
/// `None` when even that parse fails. The tag completer and the fact
/// completers (`facts`) read the earlier words through it.
pub(crate) fn parsed(
    command: fn() -> clap::Command,
    words: &[OsString],
) -> Option<clap::ArgMatches> {
    let words = rejoined(words);
    let words = words.iter().map(|word| unquoted(word));
    command()
        .ignore_errors(true)
        .try_get_matches_from(words)
        .ok()
}

/// `words` with each `=` joined to the words round it again: bash splits
/// `--skip-tags=plex` into `--skip-tags`, `=`, `plex` (`COMP_WORDBREAKS`),
/// and clap's bash stub passes them so; joined, as bash-completion's
/// `_get_comp_words_by_ref -n =` joins them, the parse reads `plex` as the
/// flag's value, not as a tag. zsh and fish never pass a lone `=`; one
/// with no word before it stays.
fn rejoined(words: &[OsString]) -> Vec<OsString> {
    let mut joined: Vec<OsString> = Vec::with_capacity(words.len());
    let mut join_next = false;
    for word in words {
        let is_equals = word == "=";
        match joined.last_mut() {
            Some(last) if is_equals || join_next => {
                last.push(word);
                join_next = is_equals;
            }
            _ => {
                joined.push(word.clone());
                join_next = false;
            }
        }
    }
    joined
}

/// `word` as the shell will pass it: shlex's split, POSIX shell quoting
/// (<https://docs.rs/shlex/2.0.1/shlex/fn.split.html>), when that is
/// one word; else `word` as typed (an open quote, or a fish word holding
/// a quote character).
fn unquoted(word: &OsStr) -> OsString {
    let split = word.to_str().and_then(shlex::split);
    match split.as_deref() {
        Some([one]) => OsString::from(one),
        _ => word.to_os_string(),
    }
}

/// The tags completion offers (sb-go's `getCompletionTags`) that start
/// with `typed`: Saltbox's, then `sandbox-` and each of Sandbox's, from the
/// cache at `root`; Sandbox's entry is keyed by its checkout, `sandbox`'s
/// answer (`appdata`'s `sandbox`, or `SB_SANDBOX_DIR`). That may read and
/// parse the inventory, so it is asked only when `typed` can begin a
/// Sandbox tag. Mod tags aren't offered. A missing, unreadable or corrupt
/// cache offers none.
#[must_use]
pub(crate) fn cached(root: &Path, typed: &str, sandbox: impl FnOnce() -> PathBuf) -> Vec<String> {
    let cache = TagCache::load(root);
    let starting = |repo: &Repo, typed: &str, prefix: &str| -> Vec<String> {
        cache
            .cached_tags(repo)
            .iter()
            .filter_map(|tag| completion_tag(tag))
            .filter(|tag| tag.starts_with(typed))
            .map(|tag| [prefix, tag].concat())
            .collect()
    };
    let mut tags = starting(&Repo::saltbox(root), typed, "");
    // What `typed` leaves of a Sandbox tag's own name.
    let own = typed
        .strip_prefix(SANDBOX)
        .or_else(|| SANDBOX.starts_with(typed).then_some(""));
    if let Some(own) = own {
        tags.extend(starting(&Repo::sandbox(&sandbox()), own, SANDBOX));
    }
    tags
}

/// A cached tag as completion offers it (sb-go's `completionTag`): trimmed,
/// and none when it holds a comma or a control character, or is blank.
fn completion_tag(raw: &str) -> Option<&str> {
    if raw.contains(',') || raw.chars().any(char::is_control) {
        return None;
    }
    Some(raw.trim()).filter(|tag| !tag.is_empty())
}

/// `current` as the part kept and the part completed, the one after its
/// last comma; the whitespace that starts that part is kept: the install
/// command trims each tag, so the typed whitespace stays in the word while
/// the rest is matched. `None` for a word with a control character, or
/// starting with a quote (fish passes an unparsed opening one), which gets
/// no candidates.
///
/// Why not clap's `Arg::value_delimiter`: the engine would pass only the
/// part after the last comma (`rsplit_delimiter`, `clap_complete` 4.6.12
/// `engine/complete.rs`), and sb-go's rules need the whole word: tags
/// earlier in it are left out, and a leading quote gets no candidates.
fn split(current: &str) -> Option<(&str, &str)> {
    if current.chars().any(char::is_control) || current.starts_with(['\'', '"']) {
        return None;
    }
    let completed = current.rfind(',').map_or(0, |comma| comma + 1);
    let typed = current[completed..].trim_start();
    Some(current.split_at(current.len() - typed.len()))
}

/// The candidates for `current` (sb-go's `completeInstallTags`): the part
/// after its last comma is completed, what comes before it kept
/// ([`split`]); tags given in `earlier` words or earlier in `current` are
/// left out; sorted, each once (a tag the cache lists twice is dropped
/// after the sort, where a set of every tag offered cost an insert a tag).
#[must_use]
pub(crate) fn candidates(tags: &[String], earlier: &[String], current: &str) -> Vec<String> {
    let Some((kept, typed)) = split(current) else {
        return Vec::new();
    };
    let mut selected: BTreeSet<&str> = earlier
        .iter()
        .flat_map(|word| word.split(','))
        .map(str::trim)
        .collect();
    if let Some((before, _)) = current.rsplit_once(',') {
        selected.extend(before.split(',').map(str::trim));
    }
    let mut out = Vec::new();
    for tag in tags.iter().filter_map(|tag| completion_tag(tag)) {
        if tag.starts_with(typed) && !selected.contains(tag) {
            out.push([kept, tag].concat());
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
