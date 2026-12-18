//! The reply to a completion request (spec, decision 11): clap's engine's
//! candidates (`clap_complete::engine::complete`), without the hidden
//! commands and flags, written as clap's adapter for the shell writes
//! them (`clap_complete` 4.6.11, `env/shells.rs`, each adapter's
//! `write_complete`; `unstable-dynamic`, ADR-001).
//!
//! Why not clap's adapters as they are: the engine keeps a hidden
//! candidate when no shown one matches the typed prefix
//! (`engine/complete.rs:217-218`, clap issue #3951: "keep a completion
//! hidden unless there are no visible choices"), so `sb self<Tab>` offered
//! `self-update`; and it adds every flag on an empty word
//! (`engine/complete.rs`, `complete_option`, `arg.is_empty()`), where
//! sb-go offers them only after a `-`. `clap_complete` has no option or
//! hook for either (clap issue #5058 left that customisation for later),
//! and `EnvCompleter` is the extension point `CompleteEnv::shells` takes
//! (<https://docs.rs/clap_complete/4.6.11/clap_complete/env/trait.EnvCompleter.html>).

use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::path::Path;

use clap_complete::engine::CompletionCandidate;

use crate::{Shell, describe};

/// Write the reply to the request `args` (the words after `--`, `sb`
/// first) from `shell`'s stub to `buf`: the index and separator from the
/// environment the stub sets, as clap's adapters read them.
///
/// # Errors
///
/// The engine's (a request it can't place) and `buf`'s.
pub(crate) fn write(
    shell: Shell,
    cmd: &mut clap::Command,
    args: Vec<OsString>,
    current_dir: Option<&Path>,
    buf: &mut dyn Write,
) -> std::io::Result<()> {
    let var = |name: &str| std::env::var(name).ok();
    let (args, index) = request(shell, args, var("_CLAP_COMPLETE_INDEX"));
    let candidates = clap_complete::engine::complete(cmd, args.clone(), index, current_dir)?;
    let shown = shown(cmd, &args, index, candidates);
    let stub = Stub {
        ifs: var("_CLAP_IFS"),
        comp_type: var("_CLAP_COMPLETE_COMP_TYPE"),
        columns: var(describe::COLUMNS_VAR),
    };
    respond(shell, &shown, &stub, buf)
}

/// What the stub passed besides the words: the separator, and bash's
/// `COMP_TYPE` and width (only bash's stub passes those two).
#[derive(Debug, Default)]
struct Stub {
    ifs: Option<String>,
    comp_type: Option<String>,
    columns: Option<String>,
}

/// `candidates` written for `shell`: bash's descriptions on a listing
/// call with the width known (spec, "Descriptions in bash"; the module
/// `describe`), else clap's format ([`format`]).
fn respond(
    shell: Shell,
    candidates: &[CompletionCandidate],
    stub: &Stub,
    buf: &mut dyn Write,
) -> std::io::Result<()> {
    let ifs = stub.ifs.as_deref();
    if shell == Shell::Bash && describe::listing(stub.comp_type.as_deref()) {
        let columns = stub
            .columns
            .as_deref()
            .and_then(|columns| columns.parse().ok());
        if let Some(entries) = columns.and_then(|columns| describe::described(candidates, columns))
        {
            return write!(buf, "{}", entries.join(ifs.unwrap_or("\n")));
        }
    }
    format(shell, candidates, ifs, buf)
}

/// The words and the current word's index as clap's adapter for `shell`
/// takes them: bash's and zsh's stubs pass the index (`index`, 0 when
/// unset or not a number), and zsh's passes no word for an empty one at
/// the end, so one is added; fish's current word is the last.
fn request(shell: Shell, mut args: Vec<OsString>, index: Option<String>) -> (Vec<OsString>, usize) {
    let index = match shell {
        Shell::Fish => args.len().saturating_sub(1),
        Shell::Bash | Shell::Zsh => index.and_then(|i| i.parse().ok()).unwrap_or_default(),
    };
    if shell == Shell::Zsh && args.len() == index {
        args.push(OsString::new());
    }
    (args, index)
}

/// `candidates` without those for a hidden command or argument of the
/// command being completed. A hidden candidate of another kind stays, as
/// the engine keeps it: a shown command's hidden alias (`accounts.yml` for
/// `edit accounts`), a dot file. On an empty word, without the flags
/// (spec, difference 6, the maintainer, 2026-12-04): sb-go's cobra
/// completion offers them only after a `-`, and where only flags fit,
/// every shell would insert their common `--`. Why not the engine: its
/// `complete_option` adds every flag on an empty word, with no option on
/// `CompleteEnv`, `Shells` or the engine to stop it (the module's "Why
/// not"). The rest in alphabetical order.
fn shown(
    cmd: &clap::Command,
    args: &[OsString],
    index: usize,
    candidates: Vec<CompletionCandidate>,
) -> Vec<CompletionCandidate> {
    let completed = completed_command(cmd, args, index);
    let empty_word = args.get(index).is_none_or(|word| word.is_empty());
    let mut shown: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| !(candidate.is_hide_set() && for_hidden(completed, candidate)))
        .filter(|candidate| !(empty_word && is_flag(candidate)))
        .collect();
    // Alphabetical, by the text (spec, "Every list is in alphabetical
    // order"): the engine orders by heading and declaration, and clap's
    // stubs keep the reply's order (bash's `-o nosort`, zsh's `_describe
    // -V`, fish's `--keep-order`), so the order is set here, for every
    // shell at once, and no stub changes.
    shown.sort_by(|a, b| a.get_value().cmp(b.get_value()));
    shown
}

/// The command the word at `index` belongs to, found as the engine finds
/// it: each earlier word that names a subcommand of the command so far
/// (hidden ones included) moves to it, the binary's name aside
/// (`engine/complete.rs`, `complete`'s loop).
fn completed_command<'a>(
    cmd: &'a clap::Command,
    args: &[OsString],
    index: usize,
) -> &'a clap::Command {
    let binary = usize::from(!cmd.is_no_binary_name_set());
    args.iter()
        .take(index)
        .skip(binary)
        .fold(cmd, |current, word| {
            word.to_str()
                .and_then(|word| current.find_subcommand(word))
                .unwrap_or(current)
        })
}

/// Whether `candidate` is for a hidden subcommand or argument of
/// `command`: the engine names its candidates' items by id,
/// `command::<name>` and `arg::<id>` (`engine/complete.rs`,
/// `populate_command_candidate` and `populate_arg_candidate`; the tests
/// check that format on sb's tree).
fn for_hidden(command: &clap::Command, candidate: &CompletionCandidate) -> bool {
    let Some(id) = candidate.get_id() else {
        return false;
    };
    if let Some(name) = id.strip_prefix(COMMAND_ID) {
        command
            .get_subcommands()
            .any(|sub| sub.get_name() == name && sub.is_hide_set())
    } else if let Some(arg) = id.strip_prefix(ARG_ID) {
        command
            .get_arguments()
            .any(|a| a.get_id() == arg && a.is_hide_set())
    } else {
        false
    }
}

/// The start of the id the engine gives a subcommand's candidate,
/// `command::<name>` (`engine/complete.rs`, `populate_command_candidate`).
const COMMAND_ID: &str = "command::";

/// The start of the id the engine gives every flag and option candidate,
/// long or short, `arg::<id>`, and nothing else
/// (`engine/complete.rs`, `populate_arg_candidate`; a value, a tag or a
/// file name has no id). The `=4.6.11` pin and the tests hold the format.
const ARG_ID: &str = "arg::";

/// Whether `candidate` is a flag, by its id ([`ARG_ID`]): a file named
/// `-x` is no flag.
fn is_flag(candidate: &CompletionCandidate) -> bool {
    candidate.get_id().is_some_and(|id| id.starts_with(ARG_ID))
}

/// `candidates` as clap's adapter for `shell` writes them
/// (`env/shells.rs`): bash, the values joined by `ifs` (newline when the
/// stub sets none); zsh, each value with `\` and `:` escaped and its
/// help's first line after a `:`, joined the same way; fish, a line each,
/// the help's first line after a tab.
fn format(
    shell: Shell,
    candidates: &[CompletionCandidate],
    ifs: Option<&str>,
    buf: &mut dyn Write,
) -> std::io::Result<()> {
    // Buffer writes (`std::io::BufWriter`,
    // <https://doc.rust-lang.org/std/io/struct.BufWriter.html>) so a
    // line-buffered stdout (`StdoutLock`) emits one write per completion
    // reply instead of one per candidate line.
    let mut out = BufWriter::new(buf);
    let separator = ifs.unwrap_or("\n");
    for (i, candidate) in candidates.iter().enumerate() {
        let value = candidate.get_value().to_string_lossy();
        // The help's first line, which bash's reply doesn't carry.
        let help = || {
            candidate.get_help().map(|help| {
                help.to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
        };
        match shell {
            Shell::Bash | Shell::Zsh if i != 0 => write!(out, "{separator}")?,
            _ => {}
        }
        match shell {
            Shell::Bash => write!(out, "{value}")?,
            Shell::Zsh => {
                write!(out, "{}", value.replace('\\', "\\\\").replace(':', "\\:"))?;
                if let Some(help) = help() {
                    write!(out, ":{}", help.replace('\\', "\\\\"))?;
                }
            }
            Shell::Fish => {
                write!(out, "{value}")?;
                if let Some(help) = help() {
                    write!(out, "\t{help}")?;
                }
                writeln!(out)?;
            }
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests;
