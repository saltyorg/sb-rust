//! The fact completers for `sb fact get` and `sb fact list` (completion
//! spec, "Facts for `sb fact get` and `sb fact list`"; decision 15):
//! apps, then instances, then keys, read from the facts store through
//! sb-config's read-only `facts::read::Store`, as the calling user,
//! without sudo and without a lock.
//!
//! Names only: the file's values are parsed with it and dropped with the
//! process. A name with whitespace or a control character is left out,
//! as the tag completer leaves such tags out, and any error (no
//! directory, a symlink, a file that can't be read or parsed) gives no
//! candidates. Nothing is written or logged. Why no names cache: one a
//! root run wrote would go stale between Saltbox runs, since Ansible
//! writes the store and sb doesn't.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use sb_config::facts::{self, read::Store};

/// The command whose subcommands the completers serve.
pub const FACT: &str = "fact";
/// The positionals' ids (`sb fact get`'s and `sb fact list`'s).
pub const APP: &str = "app";
pub const INSTANCE: &str = "instance";
pub const KEY: &str = "key";

/// The group every candidate is in, for the reason the tag completer
/// gives its own (`tags::candidate`): sb's reply never shows it.
const GROUP: &str = "facts";

/// Which names a completer offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want<'a> {
    Apps,
    Instances { app: &'a str },
    Keys { app: &'a str, instance: &'a str },
}

/// The completer for the app positional: the store's `*.ini` names,
/// for clap's `Arg::add` through the derive's `add`
/// (<https://docs.rs/clap_complete/4.6.11/clap_complete/engine/struct.ArgValueCompleter.html>;
/// `unstable-dynamic`, pinned exactly: ADR-001).
#[must_use]
pub fn apps() -> ArgValueCompleter {
    ArgValueCompleter::new(|current: &OsStr| complete(current, Want::Apps))
}

/// The completer for the instance positional: the instances of the app
/// given in the earlier words, parsed with `command`'s tree as the tag
/// completer parses them.
#[must_use]
pub fn instances(command: fn() -> clap::Command) -> ArgValueCompleter {
    ArgValueCompleter::new(move |current: &OsStr| {
        let Some((app, _)) = request(command) else {
            return Vec::new();
        };
        complete(current, Want::Instances { app: &app })
    })
}

/// The completer for the key positional: the keys of the app's instance
/// given in the earlier words.
#[must_use]
pub fn keys(command: fn() -> clap::Command) -> ArgValueCompleter {
    ArgValueCompleter::new(move |current: &OsStr| {
        let Some((app, Some(instance))) = request(command) else {
            return Vec::new();
        };
        complete(
            current,
            Want::Keys {
                app: &app,
                instance: &instance,
            },
        )
    })
}

/// The app and instance given in this request's earlier words.
fn request(command: fn() -> clap::Command) -> Option<(String, Option<String>)> {
    earlier(command, &crate::tags::request_words()?)
}

/// The app and instance `words` (sb and its arguments) give `sb fact
/// get` or `sb fact list`, by clap's own parse (`tags::parsed`), so a
/// global flag's value (`--color never`) is never taken for one.
fn earlier(command: fn() -> clap::Command, words: &[OsString]) -> Option<(String, Option<String>)> {
    let matches = crate::tags::parsed(command, words)?;
    let (_, sub) = matches.subcommand_matches(FACT)?.subcommand()?;
    let get = |id: &str| sub.try_get_one::<String>(id).ok().flatten().cloned();
    Some((get(APP)?, get(INSTANCE)))
}

/// The candidates for `current` from the store under the Saltbox root
/// (`SB_SALTBOX_DIR`, as every command reads it).
fn complete(current: &OsStr, want: Want<'_>) -> Vec<CompletionCandidate> {
    let dir = facts::directory(std::env::var_os("SB_SALTBOX_DIR"));
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    names(&dir, want)
        .map_or_default(|names| offered(names, current))
        .into_iter()
        .map(|name| CompletionCandidate::new(name).tag(Some(GROUP.into())))
        .collect()
}

/// The names `want` asks for in the facts directory `dir`; `None` on any
/// error or a name that isn't there.
fn names(dir: &Path, want: Want<'_>) -> Option<Vec<String>> {
    let store = Store::open(dir).ok()?;
    let (app, instance) = match want {
        Want::Apps => return store.apps().ok(),
        Want::Instances { app } => (app, None),
        Want::Keys { app, instance } => (app, Some(instance)),
    };
    let role = store.role(app).ok()??;
    match instance {
        None => Some(role.instances.into_iter().map(|i| i.name).collect()),
        Some(instance) => role
            .instances
            .into_iter()
            .find(|i| i.name == instance)
            .map(|i| i.facts.into_iter().map(|fact| fact.key).collect()),
    }
}

/// The names offered for `current`: those that start with it, without
/// whitespace or a control character, sorted, each once. A current word
/// with a control character gets none.
fn offered(mut names: Vec<String>, current: &str) -> Vec<String> {
    if current.chars().any(char::is_control) {
        return Vec::new();
    }
    names.retain(|name| {
        !name.is_empty()
            && name.starts_with(current)
            && !name.chars().any(|c| c.is_whitespace() || c.is_control())
    });
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests;
