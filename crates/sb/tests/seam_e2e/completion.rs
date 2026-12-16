//! Tab completion through the binary, with no shell (completion spec,
//! Testing strategy): a request is `SB_COMPLETE=<shell> sb -- <words>`,
//! as clap's stubs make it, with the cache in the test's Saltbox root.
//! sb-go's `cmd/tag_completion_test.go` `TestInstallCompletionProtocol`
//! cases, `generate`, and that a request prints only candidates, is never
//! logged and runs as the calling user.

use crate::common;
use crate::nobody;
use crate::root_gate;
use crate::sb_go_files;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use assert_cmd::prelude::*;

/// A Saltbox root whose cache holds `tags` for Saltbox, or `text` as the
/// file when given; world-readable, so `nobody` can read it too.
fn saltbox(tags: &[&str], text: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let cache = text.map_or_else(
        || {
            let entry = serde_json::json!({ "commit": "a", "tags": tags });
            serde_json::json!({ dir.path().display().to_string(): entry }).to_string()
        },
        ToString::to_string,
    );
    let file = dir.path().join("cache.json");
    std::fs::write(&file, cache).expect("cache");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    dir
}

/// A fish request for `words` (after `sb`) against `root`, logging under
/// `logs`: fish's stub passes the words up to the cursor, the current one
/// last, and no index; each candidate on its own line, a flag's help
/// after a tab (`clap_complete` 4.6.11, `env/shells.rs`).
fn request(root: &Path, logs: &Path, words: &[&str]) -> std::process::Output {
    common::sb()
        .env("SB_COMPLETE", "fish")
        .env("SB_SALTBOX_DIR", root)
        .env("SB_LOG_DIR", logs)
        .env_remove("_CLAP_COMPLETE_INDEX")
        .arg("--")
        .arg("sb")
        .args(words)
        .output()
        .expect("run sb")
}

/// The candidates `request` printed, after checking it succeeded and
/// printed nothing else.
fn candidates(output: &std::process::Output) -> Vec<String> {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout.clone())
        .expect("UTF-8")
        .lines()
        .map(ToString::to_string)
        .collect()
}

const TAGS: &[&str] = &["sonarr", "plex", "radarr"];
const VERBOSE: &str = "--verbose\tIncrease verbosity level (can be used multiple times, e.g. -vvv)";

/// sb-go's protocol cases, through the binary. On an empty word the tags
/// come alone, as sb-go's: flags only after a `-` (spec, difference 6).
#[test]
fn sb_gos_protocol_cases() {
    let good = saltbox(TAGS, None);
    let corrupt = saltbox(&[], Some("{broken JSON"));
    let logs = tempfile::tempdir().expect("temp dir");
    let cases: &[(&str, &tempfile::TempDir, &[&str], &[&str])] = &[
        ("noun prefix", &good, &["install", "so"], &["sonarr"]),
        (
            "comma noun",
            &good,
            &["install", "plex,so"],
            &["plex,sonarr"],
        ),
        (
            "quoted comma whitespace",
            &good,
            &["install", "plex, so"],
            &["plex, sonarr"],
        ),
        ("long flags", &good, &["install", "--ver"], &[VERBOSE]),
        (
            "flags after noun",
            &good,
            &["install", "plex", "--no"],
            &["--no-cache\tSkip the tag cache and tag validation"],
        ),
        (
            "extra variable value",
            &good,
            &["install", "--extra-vars", "so"],
            &[],
        ),
        (
            "extra variable equals",
            &good,
            &["install", "--extra-vars=so"],
            &[],
        ),
        (
            "skip tag value",
            &good,
            &["install", "--skip-tags", "so"],
            &[],
        ),
        (
            "skip tags equals",
            &good,
            &["install", "--skip-tags=so"],
            &[],
        ),
        (
            "corrupt cache still no files",
            &corrupt,
            &["install", "so"],
            &[],
        ),
        (
            "flags unaffected by corrupt cache",
            &corrupt,
            &["install", "--ver"],
            &[VERBOSE],
        ),
    ];
    for (name, root, words, want) in cases {
        let got = candidates(&request(root.path(), logs.path(), words));
        assert_eq!(got, *want, "{name}");
    }
    let words = ["install", "--extra-vars", "sonarr", "plex", ""];
    let got = candidates(&request(good.path(), logs.path(), &words));
    assert_eq!(got, ["radarr", "sonarr"], "{got:?}");
    // A request is never logged: the directory a root run would log in
    // was never made.
    assert_eq!(std::fs::read_dir(logs.path()).expect("list").count(), 0);
}

/// `sb list --refresh` is offered, with its help (ansible spec,
/// decision 21), in each shell.
#[test]
fn list_offers_refresh() {
    let root = saltbox(TAGS, None);
    let logs = tempfile::tempdir().expect("temp dir");
    let got = candidates(&request(root.path(), logs.path(), &["list", "--re"]));
    assert_eq!(
        got,
        ["--refresh\tRebuild the Saltbox and Sandbox tag caches before listing"]
    );
    for shell in ["bash", "zsh"] {
        let words = ["list", "--re"];
        let got = reply(shell, root.path(), &words, words.len());
        assert!(got.contains("--refresh"), "{shell}: {got:?}");
    }
}

/// Bash's and zsh's stubs pass the current word's index, and the words
/// after the cursor too: only the words before it are earlier tags.
#[test]
fn the_index_marks_the_current_word() {
    let root = saltbox(&["sonarr", "plex", "radarr", "sabnzbd"], None);
    for shell in ["bash", "zsh"] {
        let output = common::sb()
            .env("SB_COMPLETE", shell)
            .env("SB_SALTBOX_DIR", root.path())
            .env("_CLAP_COMPLETE_INDEX", "3")
            .args(["--", "sb", "install", "plex", "s", "sonarr"])
            .output()
            .expect("run sb");
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).expect("UTF-8");
        let got: Vec<&str> = text
            .split(['\n', ':'])
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(got, ["sabnzbd", "sonarr"], "{shell}: {text:?}");
    }
}

/// A request from `shell`'s stub for `words` (after `sb`), the current
/// word at `index` (bash's and zsh's `_CLAP_COMPLETE_INDEX`; fish passes
/// none), with `root`'s cache; its reply, after checking it succeeded and
/// printed nothing else.
fn reply(shell: &str, root: &Path, words: &[&str], index: usize) -> String {
    let logs = tempfile::tempdir().expect("temp dir");
    let output = common::sb()
        .env("SB_COMPLETE", shell)
        .env("SB_SALTBOX_DIR", root)
        .env("SB_LOG_DIR", logs.path())
        .env("_CLAP_COMPLETE_INDEX", index.to_string())
        .env("_CLAP_IFS", "\n")
        .args(["--", "sb"])
        .args(words)
        .output()
        .expect("run sb");
    assert!(output.status.success(), "{shell} {words:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{shell} {words:?}: {output:?}");
    String::from_utf8(output.stdout).expect("UTF-8")
}

/// Hidden commands and flags are never offered, whatever the prefix,
/// in each shell (spec, "Hidden commands and flags are never offered"):
/// the completion report's cases, `help`'s copies of the commands, the
/// hidden `--verbose` and a hidden name typed in full. `clap_complete`
/// offers each when nothing shown matches.
#[test]
fn hidden_commands_and_flags_are_never_offered() {
    let root = saltbox(TAGS, None);
    let cases: &[&[&str]] = &[
        &["self"],
        &["comp"],
        &["setu"],
        &["gh"],
        &["update-"],
        &["rest"],
        &["self-update"],
        &["help", "self"],
        &["announcements", "p"],
        &["announcements", "c"],
        &["announcements", "r"],
        &["update", "--skip-g"],
        &["update", "--skip-git"],
        &["update", "--verify"],
        &["update", "--verb"],
        &["install", "--force"],
        &["completion", "install", "--a"],
    ];
    for shell in ["bash", "zsh", "fish"] {
        for words in cases {
            let got = reply(shell, root.path(), words, words.len());
            assert_eq!(got, "", "{shell} {words:?}");
        }
    }
}

/// What stays: a hidden command's own shown flags once its name is
/// typed, a shown command's hidden alias on a prefix, and shown items.
#[test]
fn shown_items_and_aliases_still_complete() {
    let root = saltbox(TAGS, None);
    let flags = reply("fish", root.path(), &["self-update", "--"], 2);
    let flags: Vec<&str> = flags
        .lines()
        .map(|line| line.split('\t').next().unwrap_or_default())
        .collect();
    assert_eq!(flags, ["--channel", "--color", "--help", "--yes"]);
    assert_eq!(
        reply("fish", root.path(), &["edit", "accounts."], 2),
        "accounts.yml\tAccounts\n"
    );
    assert_eq!(reply("bash", root.path(), &["up"], 1), "update");
    assert_eq!(
        reply("zsh", root.path(), &["up"], 1),
        "update:Update Saltbox & Sandbox"
    );
}

/// On an empty word where only flags would be offered, nothing is
/// (spec, difference 6, flags only after a `-`): the shells inserted `--`.
/// A typed `-` gets the flags.
#[test]
fn an_empty_word_with_only_flags_gets_nothing() {
    let tags = saltbox(TAGS, None);
    let empty = saltbox(&[], None);
    let corrupt = saltbox(&[], Some("{broken JSON"));
    let missing = tempfile::tempdir().expect("temp dir");
    let cases: &[(&Path, &[&str])] = &[
        (tags.path(), &["update", ""]),
        (tags.path(), &["version", ""]),
        (tags.path(), &["branch", ""]),
        (tags.path(), &["docker", "restart", ""]),
        (tags.path(), &["update", "--skip-self-update", ""]),
        (empty.path(), &["install", ""]),
        (corrupt.path(), &["install", ""]),
        (missing.path(), &["install", ""]),
    ];
    for shell in ["bash", "zsh", "fish"] {
        for (root, words) in cases {
            // `sb` is word 0.
            let index = words.len();
            assert_eq!(reply(shell, root, words, index), "", "{shell} {words:?}");
            // zsh's stub passes no word for an empty one at the end.
            if shell == "zsh" {
                let typed = &words[..index - 1];
                assert_eq!(reply(shell, root, typed, index), "", "{shell} {typed:?}");
            }
        }
        let dash = reply(shell, tags.path(), &["update", "-"], 2);
        assert!(dash.contains("--keep-branch"), "{shell}: {dash:?}");
    }
}

/// The candidates' texts in `shell`'s reply, flags included: the text
/// before a description (fish's tab, zsh's colon).
fn texts(shell: &str, reply: &str) -> Vec<String> {
    reply
        .lines()
        .map(|line| match shell {
            "fish" => line.split('\t').next().unwrap_or_default(),
            "zsh" => line.split(':').next().unwrap_or_default(),
            _ => line,
        })
        .map(ToOwned::to_owned)
        .collect()
}

/// Flags are offered only once the word starts with `-`, as sb-go's
/// cobra completion (spec, difference 6, the maintainer, 2026-12-04), in
/// each shell: an empty word gets the commands, subcommands, tags or
/// values alone; `-` and `--` the flags as before; a flag's value its
/// values; a word after `--` what the engine offers there, never a flag.
#[test]
fn flags_are_offered_only_after_a_dash() {
    let tags = saltbox(TAGS, None);
    let missing = tempfile::tempdir().expect("temp dir");
    let install_flags = [
        "--color",
        "--extra-vars",
        "--help",
        "--no-cache",
        "--skip-tags",
        "--verbose",
    ];
    let cases: &[(&Path, &[&str], &[&str])] = &[
        (tags.path(), &["install", ""], &["plex", "radarr", "sonarr"]),
        (tags.path(), &["install", "plex", ""], &["radarr", "sonarr"]),
        (
            tags.path(),
            &["docker", ""],
            &["ps", "restart", "start", "stop"],
        ),
        (tags.path(), &["--color", ""], &["always", "auto", "never"]),
        (
            tags.path(),
            &["update", "--migrations", ""],
            &["run", "skip"],
        ),
        (tags.path(), &["-"], &["--color", "-h"]),
        (tags.path(), &["--"], &["--color", "--help"]),
        (tags.path(), &["--c"], &["--color"]),
        (
            tags.path(),
            &["install", "-"],
            &["--color", "--no-cache", "-e", "-h", "-s", "-v"],
        ),
        (tags.path(), &["install", "--"], &install_flags),
        (missing.path(), &["install", "--"], &install_flags),
        (
            tags.path(),
            &["install", "--", ""],
            &["plex", "radarr", "sonarr"],
        ),
        (tags.path(), &["install", "--", "-"], &[]),
    ];
    for shell in ["bash", "zsh", "fish"] {
        for (root, words, want) in cases {
            let got = texts(shell, &reply(shell, root, words, words.len()));
            assert_eq!(got, *want, "{shell} {words:?}");
            // zsh's stub passes no word for an empty one at the end.
            if shell == "zsh" && words.last() == Some(&"") {
                let typed = &words[..words.len() - 1];
                let got = texts(shell, &reply(shell, root, typed, words.len()));
                assert_eq!(got, *want, "{shell} {typed:?}");
            }
        }
        // The commands alone, `help` among them, at the top and after
        // `--`.
        for words in [&[""][..], &["--", ""]] {
            let top = texts(shell, &reply(shell, tags.path(), words, words.len()));
            assert!(
                top.iter().all(|value| !value.starts_with('-')),
                "{shell} {words:?}: {top:?}"
            );
            for command in ["help", "install", "update", "version"] {
                assert!(
                    top.iter().any(|value| value == command),
                    "{shell} {words:?}: {top:?}"
                );
            }
        }
    }
}

/// Every list is in alphabetical order, in each shell (spec, "Every list
/// is in alphabetical order", the maintainer's rule of 2026-11-20):
/// commands, subcommands, flags, values and tags, by their text.
#[test]
fn every_list_is_alphabetical() {
    let root = saltbox(&["sonarr", "plex", "radarr"], None);
    let cases: &[&[&str]] = &[
        &[""],
        &["docker", ""],
        &["update", "-"],
        &["install", ""],
        &["install", "plex", "--"],
        &["--color", ""],
        &["help", ""],
        &["edit", ""],
    ];
    for shell in ["bash", "zsh", "fish"] {
        for words in cases {
            let text = reply(shell, root.path(), words, words.len());
            let values: Vec<&str> = text
                .lines()
                .map(|line| line.split(['\t', ':']).next().unwrap_or_default())
                .collect();
            let mut sorted = values.clone();
            sorted.sort_unstable();
            assert!(values.len() > 1, "{shell} {words:?}: {text:?}");
            assert_eq!(values, sorted, "{shell} {words:?}");
        }
    }
    let top = reply("fish", root.path(), &[""], 1);
    let top: Vec<&str> = top
        .lines()
        .map(|line| line.split('\t').next().unwrap_or_default())
        .collect();
    assert_eq!(top[..3], ["announcements", "bench", "branch"], "{top:?}");
}

/// A bash request as the stub makes it on `COMP_TYPE` `comp_type`, with
/// `$COLUMNS` `columns` (none when `None`); bash's reply, its entries split
/// at the stub's separator.
fn bash_reply(root: &Path, words: &[&str], comp_type: &str, columns: Option<&str>) -> Vec<String> {
    let logs = tempfile::tempdir().expect("temp dir");
    let mut sb = common::sb();
    sb.env("SB_COMPLETE", "bash")
        .env("SB_SALTBOX_DIR", root)
        .env("SB_LOG_DIR", logs.path())
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .env("_CLAP_COMPLETE_COMP_TYPE", comp_type)
        .env("_CLAP_IFS", "\u{b}")
        .args(["--", "sb"])
        .args(words);
    match columns {
        Some(columns) => sb.env("_SB_COMPLETE_COLUMNS", columns),
        None => sb.env_remove("_SB_COMPLETE_COLUMNS"),
    };
    let output = sb.output().expect("run sb");
    assert!(output.status.success(), "{words:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{words:?}: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8")
        .split('\u{b}')
        .map(ToOwned::to_owned)
        .collect()
}

/// bash lists show descriptions on a listing call (spec, "Descriptions in
/// bash"): `?` (63), `!` (33) and `@` (64), padded to the longest name and
/// cut to the width less one column. A Tab that inserts (9),
/// menu-complete (37), one candidate, a candidate without help, a narrow
/// terminal or no width get the names only.
#[test]
fn bash_lists_show_descriptions() {
    let root = saltbox(TAGS, None);
    let docker = ["docker", "s"];
    for comp_type in ["63", "33", "64"] {
        assert_eq!(
            bash_reply(root.path(), &docker, comp_type, Some("80")),
            [
                "start  (Start Docker containers managed by Saltbox)",
                "stop   (Stop Docker containers managed by Saltbox)",
            ],
            "{comp_type}"
        );
    }
    for comp_type in ["9", "37", "42", ""] {
        assert_eq!(
            bash_reply(root.path(), &docker, comp_type, Some("80")),
            ["start", "stop"],
            "{comp_type}"
        );
    }
    // One candidate, no width, a width too narrow for 20 columns of
    // description: names.
    assert_eq!(
        bash_reply(root.path(), &["up"], "63", Some("80")),
        ["update"]
    );
    assert_eq!(
        bash_reply(root.path(), &docker, "63", None),
        ["start", "stop"]
    );
    assert_eq!(
        bash_reply(root.path(), &docker, "63", Some("x")),
        ["start", "stop"]
    );
    assert_eq!(
        bash_reply(root.path(), &docker, "63", Some("29")),
        ["start", "stop"]
    );
    // 31 columns: 30 for the line, the name and its four, 21 left.
    assert_eq!(
        bash_reply(root.path(), &docker, "63", Some("31")),
        [
            "start  (Start Docker contain…)",
            "stop   (Stop Docker containe…)"
        ]
    );
    // Tags have no help: the grid of names stays, with no flags in it.
    let install = bash_reply(root.path(), &["install", ""], "63", Some("80"));
    assert_eq!(install, ["plex", "radarr", "sonarr"]);
    // Every line fits the width less one, and keeps its name first.
    let top = bash_reply(root.path(), &[""], "63", Some("60"));
    assert!(top.len() > 10, "{top:?}");
    for entry in &top {
        assert!(entry.chars().count() <= 59, "{entry:?}");
        assert!(entry.contains("  ("), "{entry:?}");
    }
    assert!(top.iter().any(|entry| entry.ends_with("…)")), "{top:?}");
}

/// No described entry is a pattern bash would expand: clap's stub fills
/// COMPREPLY from an unquoted `$( )`, so a `*`, `?` or `[`, or an extglob
/// opener (bash-completion turns extglob on), in a description would be
/// matched against file names (and dropped with nullglob, or fail the
/// completion with failglob). Every command's and its subcommands' lists.
#[test]
fn no_description_is_a_glob() {
    let root = saltbox(TAGS, None);
    let top = bash_reply(root.path(), &[""], "63", Some("300"));
    let commands: Vec<String> = top
        .iter()
        .filter_map(|entry| entry.split_whitespace().next())
        .filter(|name| !name.starts_with('-'))
        .map(ToOwned::to_owned)
        .collect();
    assert!(commands.len() > 10, "{top:?}");
    let mut entries = top;
    for command in &commands {
        for word in ["", "-", "--"] {
            entries.extend(bash_reply(root.path(), &[command, word], "63", Some("300")));
        }
    }
    let described: Vec<&String> = entries
        .iter()
        .filter(|entry| entry.contains("  ("))
        .collect();
    assert!(described.len() > 50, "{described:?}");
    for entry in described {
        assert!(!entry.contains(['*', '?', '[', ']']), "{entry}");
        for opener in ["?(", "*(", "+(", "@(", "!("] {
            assert!(!entry.contains(opener), "{entry}");
        }
    }
}

/// Without `SB_COMPLETE`, or with it empty or `0`, sb runs as normal.
#[test]
fn an_unset_empty_or_zero_variable_runs_sb() {
    for value in [None, Some(""), Some("0")] {
        let mut sb = common::sb();
        if let Some(value) = value {
            sb.env("SB_COMPLETE", value);
        } else {
            sb.env_remove("SB_COMPLETE");
        }
        let output = sb.args(["--", "sb", "v"]).output().expect("run sb");
        // `--` then words: a usage error of the real parse, not candidates.
        assert_eq!(output.status.code(), Some(2), "{value:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{value:?}: {output:?}");
    }
}

/// `completion generate <shell>` prints clap's stub for `sb`, calling
/// `sb` on `PATH` with `SB_COMPLETE`; another shell is a usage error.
#[test]
fn generate_prints_the_stub_for_sb() {
    for (shell, first) in [
        ("bash", "\n_clap_complete_sb() {"),
        ("zsh", "#compdef sb"),
        (
            "fish",
            "complete --keep-order --exclusive --command sb --arguments \"(set -l __sb_completion_reply (SB_COMPLETE=fish sb -- ",
        ),
    ] {
        let output = common::sb()
            .args(["completion", "generate", shell])
            .output()
            .expect("run sb");
        assert!(output.status.success(), "{shell}: {output:?}");
        let text = String::from_utf8(output.stdout).expect("UTF-8");
        assert!(text.starts_with(first), "{shell}: {text}");
        assert!(text.contains("SB_COMPLETE"), "{shell}: {text}");
        // sb's stubs, quiet when the completer fails (spec, decision 12).
        assert!(text.contains(" 2>/dev/null"), "{shell}: {text}");
        // `SB_COMPLETE=<shell> sb`, clap's own way to print the stub,
        // prints sb's too.
        let printed = common::sb()
            .env("SB_COMPLETE", shell)
            .output()
            .expect("run sb");
        assert!(printed.status.success(), "{shell}: {printed:?}");
        let printed = String::from_utf8(printed.stdout).expect("UTF-8");
        assert!(printed.contains(" 2>/dev/null"), "{shell}: {printed}");
        if shell == "zsh" {
            assert!(printed.contains("funcstack"), "{printed}");
        }
    }
    common::sb()
        .args(["completion", "generate", "powershell"])
        .assert()
        .code(2)
        .stdout("");
}

/// A broken pipe on `generate`'s output is sb's quiet 141, not a panic.
/// The read end is closed before sb starts, so the write always fails
/// (<https://doc.rust-lang.org/std/io/fn.pipe.html>), as errors.rs does.
#[test]
fn generate_into_a_closed_pipe_is_quiet() {
    let (reader, writer) = std::io::pipe().expect("pipe");
    drop(reader);
    let output = common::sb()
        .args(["completion", "generate", "bash"])
        .stdout(writer)
        .output()
        .expect("run sb");
    assert_eq!(output.status.code(), Some(141), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// Spec success criterion 3: a request as an unprivileged user reads the
/// cache, never calls sudo, writes nothing and isn't logged; so does
/// `completion generate`.
#[test]
fn a_request_runs_as_the_calling_user() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox(TAGS, None);
    let parent = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let log_dir = parent.path().join("logs");
    let sudo_dir = tempfile::tempdir().expect("temp dir");
    let sudo = "#!/bin/sh\necho 'sudo was called' >&2\nexit 42\n";
    let saltbox_dir = root.path().display().to_string();
    let env = [
        ("SB_COMPLETE", "fish"),
        ("SB_SALTBOX_DIR", saltbox_dir.as_str()),
    ];
    let (_, output, _) = nobody::sb_as_nobody(
        &["--", "sb", "install", "so"],
        &log_dir,
        sudo_dir.path(),
        sudo,
        &env,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"sonarr\n", "{output:?}");
    // Under the gate's coverage build, `nobody` can't write its profile
    // (LLVM says so on stderr); nothing else may be printed.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .lines()
            .all(|line| line.starts_with("LLVM Profile Error")),
        "{output:?}"
    );
    let sudo_dir = tempfile::tempdir().expect("temp dir");
    let (_, output, _) = nobody::sb_as_nobody(
        &["completion", "generate", "zsh"],
        &log_dir,
        sudo_dir.path(),
        sudo,
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.starts_with(b"#compdef sb\n"), "{output:?}");
    assert!(!log_dir.exists(), "an unprivileged run logged");
    let files: Vec<_> = std::fs::read_dir(root.path()).expect("list").collect();
    assert_eq!(files.len(), 1, "the request wrote in the Saltbox root");
}

/// Tests that write a stand-in shell and run it hold this from writing it
/// until its run is over (ETXTBSY otherwise).
static SPAWNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// An install root with stand-in shells: bash with bash-completion, and
/// zsh and fish answering their probes, each only if asked for.
fn install_root(shells: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    let write = |path: &str, text: &str, mode: u32| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        // An executable is written by a child: ETXTBSY otherwise
        // (`sb_cli_core::testing::write_program`).
        if mode & 0o111 == 0 {
            std::fs::write(&path, text).expect("write");
        } else {
            sb_cli_core::testing::write_program(&path, text);
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    let zsh_dir = root.path().join("usr/local/share/zsh/site-functions");
    let sysconf = root.path().join("etc/fish");
    for shell in shells {
        let script = match *shell {
            "bash" => "exit 0".to_owned(),
            "zsh" => format!("printf '%s\\n' '{}'", zsh_dir.display()),
            "fish" => format!("printf '3.6.1\\n%s\\n' '{}'", sysconf.display()),
            "broken-zsh" => "exit 4".to_owned(),
            other => panic!("no stand-in {other}"),
        };
        let name = shell.trim_start_matches("broken-");
        write(
            &format!("usr/bin/{name}"),
            &format!("#!/bin/sh\n{script}\n"),
            0o755,
        );
    }
    write("usr/share/bash-completion/bash_completion", "", 0o644);
    root
}

/// This test build of sb, never `SB_TEST_BINARY`'s: only a build with
/// sb-completion's `testing` feature installs under the test's root; any
/// other writes the host's shell directories.
fn test_build() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sb"))
}

/// The test build of sb, with its install root at `root`, under a 0077
/// umask (sh's `umask`, then exec sb). Only with the root tests asked for
/// (`root_gate`): the installing forms need root, and a run that hands
/// over to sudo would lose `SB_TEST_COMPLETION_ROOT`.
fn completion_run(root: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new("sh");
    common::apply_sb_env(&mut cmd);
    cmd.env("SB_TEST_COMPLETION_ROOT", root)
        .args(["-c", "umask 077; exec \"$0\" \"$@\""])
        .arg(test_build())
        .args(args)
        .output()
        .expect("run sb")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Bare `sb completion` and `completion install` install every
/// installed shell's file, 0644 and in 0755 directories under a 0077
/// umask, with sb-go's lines; a missing shell is skipped, not an error.
#[test]
fn completion_installs_every_installed_shell() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = install_root(&["bash", "zsh"]);
    let at = |path: &str| root.path().join(path);
    for args in [&["completion"][..], &["completion", "install"][..]] {
        let output = completion_run(root.path(), args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert_eq!(
            text(&output.stdout),
            format!(
                "Installed bash completion: {}\nInstalled zsh completion: {}\nSkipped fish completion: shell is not installed\n",
                at("usr/local/share/bash-completion/completions/sb.bash").display(),
                at("usr/local/share/zsh/site-functions/_sb").display(),
            ),
            "{args:?}"
        );
    }
    let mode = |path: &str| {
        std::fs::metadata(at(path))
            .expect("meta")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(
        mode("usr/local/share/bash-completion/completions/sb.bash"),
        0o644
    );
    assert_eq!(mode("usr/local/share/zsh/site-functions/_sb"), 0o644);
    assert_eq!(mode("usr/local/share/bash-completion"), 0o755);
    assert_eq!(mode("usr/local/share/bash-completion/completions"), 0o755);
    let zsh = std::fs::read_to_string(at("usr/local/share/zsh/site-functions/_sb")).expect("zsh");
    assert!(
        zsh.starts_with("#compdef sb\n# sb completion zsh sb\n"),
        "{zsh}"
    );
}

/// Naming a shell makes it unavailable an error, after its line (exit
/// 1); `install <shell> --allow-unavailable` doesn't (released sb-go
/// 0.1.1's self-update passes it); another shell is a usage error.
#[test]
fn a_named_unavailable_shell_is_an_error_unless_allowed() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = install_root(&["bash"]);
    for args in [
        &["completion", "fish"][..],
        &["completion", "install", "fish"][..],
    ] {
        let output = completion_run(root.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(
            text(&output.stdout),
            "Skipped fish completion: shell is not installed\n"
        );
        let stderr = text(&output.stderr);
        assert!(
            stderr.contains("fish completion unavailable: shell is not installed"),
            "{stderr}"
        );
    }
    let output = completion_run(
        root.path(),
        &["completion", "install", "fish", "--allow-unavailable"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        "Skipped fish completion: shell is not installed\n"
    );
    let output = completion_run(root.path(), &["completion", "bash"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = completion_run(root.path(), &["completion", "install", "powershell"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

/// A failed shell doesn't stop the others; the run ends with exit 1 and
/// the failure after every line.
#[test]
fn a_failed_shell_fails_the_run_after_the_others() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = install_root(&["bash", "broken-zsh", "fish"]);
    let output = completion_run(root.path(), &["completion"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert!(
        lines[0].starts_with("Installed bash completion: "),
        "{stdout}"
    );
    assert_eq!(
        lines[1],
        "Failed zsh completion: shell probe failed: exit status 4 ()"
    );
    assert!(
        lines[2].starts_with("Installed fish completion: "),
        "{stdout}"
    );
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("detect zsh: shell probe failed: exit status 4 ()"),
        "{stderr}"
    );
}

/// Only the name sb was started as gets a file (spec, "Names"): with an
/// invented second name, a symlink to sb in the bin directories, sb run
/// as itself writes `sb`'s file only, calling its own path; run as the
/// symlink, the symlink's file only, calling the symlink.
#[test]
fn only_the_started_name_gets_a_file() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let sb = std::fs::canonicalize(test_build()).expect("sb");
    let with_link = || {
        let root = install_root(&["zsh"]);
        let link = root.path().join("usr/local/bin/invented-sb");
        std::fs::create_dir_all(link.parent().expect("parent")).expect("dir");
        std::os::unix::fs::symlink(&sb, &link).expect("link");
        (root, link)
    };
    let (root, _link) = with_link();
    let output = completion_run(root.path(), &["completion", "zsh"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let dir = root.path().join("usr/local/share/zsh/site-functions");
    let own = std::fs::read_to_string(dir.join("_sb")).expect("sb's file");
    assert!(own.contains(&sb.display().to_string()), "{own}");
    assert!(!dir.join("_invented-sb").exists(), "{output:?}");
    let (root, link) = with_link();
    let output = completion_run_as(&link, root.path(), &["completion", "zsh"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let dir = root.path().join("usr/local/share/zsh/site-functions");
    let zsh = std::fs::read_to_string(dir.join("_invented-sb")).expect("the link's file");
    assert!(
        zsh.starts_with("#compdef invented-sb\n# sb completion zsh invented-sb\n"),
        "{zsh}"
    );
    assert!(zsh.contains(&link.display().to_string()), "{zsh}");
    assert!(!dir.join("_sb").exists(), "{output:?}");
}

/// sb-rust copied over sb-go's `usr/local/bin/sb`, as install.sh does,
/// with sb-go's own files there (`sb_go_files`): `sb completion install`
/// writes sb's `sb` files in their place, each calling
/// `usr/local/bin/sb`, and cleans sb-go's old and retired ones (spec,
/// "Names", replacing sb-go; verification item 8).
#[test]
fn sb_over_sb_go_installs_in_place_of_its_files() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = tempfile::tempdir().expect("temp dir");
    let sb_go = sb_go_files::SbGo::place(root.path());
    let sb = root.path().join("usr/local/bin/sb");
    std::fs::create_dir_all(sb.parent().expect("parent")).expect("bin");
    sb_cli_core::testing::copy_program(&test_build(), &sb);
    let output = completion_run_as(&sb, root.path(), &["completion", "install"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    sb_go.assert_replaced(&sb, &text(&output.stdout));
}

/// `program` (sb, a copy or a symlink to it) with its install root at
/// `root`, as [`completion_run`] runs the test build: argv[0] is
/// `program`'s path.
fn completion_run_as(program: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new("sh");
    common::apply_sb_env(&mut cmd);
    cmd.env("SB_TEST_COMPLETION_ROOT", root)
        .args(["-c", "umask 077; exec \"$0\" \"$@\""])
        .arg(program)
        .args(args)
        .output()
        .expect("run sb")
}

/// The shells' directories under an install root, and an invented
/// stand-in for sb-go at its `usr/local/bin/sb` with a file of its own
/// in each, carrying sb-go's marker (so sb's cleanup recognises them and
/// must keep them for a live program). Returns the stand-in's files and
/// their bytes.
fn sb_go_stand_in(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let bin = root.join("usr/local/bin");
    std::fs::create_dir_all(&bin).expect("bin");
    sb_cli_core::testing::write_program(
        &bin.join("sb"),
        "#!/bin/sh\n[ \"$1\" = __complete ] && echo standin-candidate\n",
    );
    let files = [
        (
            "usr/local/share/bash-completion/completions/sb.bash",
            "# sb-go completion bash sb\ncomplete -F __start_sb sb\n",
        ),
        (
            "usr/local/share/zsh/site-functions/_sb",
            "#compdef sb\n# sb-go completion zsh sb\n_sb() { :; }\n",
        ),
        (
            "etc/fish/completions/sb.fish",
            "# sb-go completion fish sb\ncomplete -c sb -a '(sb __complete)'\n",
        ),
    ];
    files
        .iter()
        .map(|(path, text)| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(&path, text).expect("stand-in's file");
            (path, text.as_bytes().to_vec())
        })
        .collect()
}

/// Each of the stand-in's files as it was, byte for byte.
fn unchanged(files: &[(PathBuf, Vec<u8>)]) {
    for (path, bytes) in files {
        let now = std::fs::read(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        assert_eq!(&now, bytes, "{} changed", path.display());
    }
}

/// sb under another name beside sb-go (spec, "Names"; the maintainer,
/// 2026-11-28): a copy `usr/local/bin/sb2`, and a symlink
/// `usr/local/bin/sb3` to a build whose file is named `sb`, each install
/// their own name's files only, calling their own path; the stand-in's
/// `sb` files stay byte for byte.
#[test]
fn another_name_installs_only_its_own_files() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = install_root(&["bash", "zsh", "fish"]);
    let standin = sb_go_stand_in(root.path());
    let bin = root.path().join("usr/local/bin");
    let sb2 = bin.join("sb2");
    sb_cli_core::testing::copy_program(&test_build(), &sb2);
    let real = root.path().join("opt/x/sb");
    std::fs::create_dir_all(real.parent().expect("parent")).expect("dir");
    sb_cli_core::testing::copy_program(&test_build(), &real);
    let sb3 = bin.join("sb3");
    std::os::unix::fs::symlink(&real, &sb3).expect("link");
    for (name, program) in [("sb2", &sb2), ("sb3", &sb3)] {
        let output = completion_run_as(program, root.path(), &["completion", "install"]);
        assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        let stdout = text(&output.stdout);
        unchanged(&standin);
        for file in [
            format!("usr/local/share/bash-completion/completions/{name}.bash"),
            format!("usr/local/share/zsh/site-functions/_{name}"),
            format!("etc/fish/completions/{name}.fish"),
        ] {
            let path = root.path().join(&file);
            let body = std::fs::read_to_string(&path).expect("its file");
            assert!(
                body.contains(&program.display().to_string()),
                "{file}: {body}"
            );
            assert!(
                stdout.contains(&format!("{}\n", path.display())),
                "{stdout}"
            );
        }
        assert!(!stdout.contains("_sb\n"), "{name}: {stdout}");
        assert!(!stdout.contains("/sb.bash\n"), "{name}: {stdout}");
        // The bash file registers its own name only.
        let bash = std::fs::read_to_string(root.path().join(format!(
            "usr/local/share/bash-completion/completions/{name}.bash"
        )))
        .expect("bash");
        assert!(
            bash.contains(&format!("-F _clap_complete_{name} {name}\n")),
            "{bash}"
        );
        assert!(!bash.contains(" sb\n"), "{bash}");
    }
}

/// `completion generate <shell>` and `SB_COMPLETE=<shell>` from a copy
/// named `sb2` register `sb2`, with clap's functions named after it, and
/// call it: generate's on `PATH`, `SB_COMPLETE`'s by the path it ran as
/// (clap's default completer). Before, both registered `sb` (spec,
/// difference 10).
#[test]
fn a_stub_follows_the_name_sb_runs_as() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sb2 = dir.path().join("sb2");
    sb_cli_core::testing::copy_program(&nobody::sb_build(), &sb2);
    let run = |shell: &str, generate: bool| {
        let mut cmd = std::process::Command::new(&sb2);
        common::apply_sb_env(&mut cmd);
        if generate {
            cmd.args(["completion", "generate", shell]);
        } else {
            cmd.env("SB_COMPLETE", shell);
        }
        let output = cmd.output().expect("run sb2");
        assert!(output.status.success(), "{shell}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    let path = sb2.display().to_string();
    for generate in [true, false] {
        let completer = if generate { "sb2" } else { path.as_str() };
        let bash = run("bash", generate);
        assert!(bash.starts_with("\n_clap_complete_sb2() {"), "{bash}");
        assert!(
            bash.contains("-F _clap_complete_sb2 sb2\n") && !bash.contains(" sb\n"),
            "{bash}"
        );
        assert!(bash.contains(&format!("\"{completer}\" -- ")), "{bash}");
        let zsh = run("zsh", generate);
        assert!(zsh.starts_with("#compdef sb2\n"), "{zsh}");
        assert!(
            zsh.contains("function _clap_dynamic_completer_sb2() {"),
            "{zsh}"
        );
        assert!(zsh.contains(&format!("        {completer} -- ")), "{zsh}");
        assert!(zsh.contains("== \"_sb2\" ]]"), "{zsh}");
        assert!(
            zsh.contains("compdef _clap_dynamic_completer_sb2 sb2\n"),
            "{zsh}"
        );
        let fish = run("fish", generate);
        assert!(
            fish.starts_with("complete --keep-order --exclusive --command sb2 "),
            "{fish}"
        );
        assert!(
            fish.contains(&format!("SB_COMPLETE=fish {completer} -- ")),
            "{fish}"
        );
    }
}

/// The root relaunch of a run through a symlink `sb3` (whose target's
/// file is named `sb`) hands the name over to the root run: sudo is
/// given `--invoked-as=sb3` before sb's arguments; a run as `sb` passes
/// its arguments as they are (spec, "Names", across the root relaunch).
#[test]
fn the_relaunch_carries_a_symlinks_name() {
    if !root_gate::requested() {
        return;
    }
    let parent = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let log_dir = parent.path().join("logs");
    // The stand-in sudo prints what it was given, a line each.
    let sudo = "#!/bin/sh\nprintf '%s\\n' \"$@\"\n";
    let given = |output: &std::process::Output| -> Vec<String> {
        assert!(output.status.success(), "{output:?}");
        text(&output.stdout)
            .lines()
            .map(ToString::to_string)
            .collect()
    };
    let sudo_dir = tempfile::tempdir().expect("temp dir");
    let (_, output, copy) = nobody::run_as_nobody(
        &nobody::sb_build(),
        Some("sb3"),
        &["completion", "install"],
        &log_dir,
        sudo_dir.path(),
        sudo,
        &[],
    );
    let args = given(&output);
    let exe = std::fs::canonicalize(&copy)
        .expect("copy")
        .display()
        .to_string();
    let at = args
        .iter()
        .position(|arg| *arg == exe)
        .unwrap_or_else(|| panic!("{args:?}"));
    assert_eq!(
        args[at + 1..],
        ["--invoked-as=sb3", "completion", "install"],
        "{args:?}"
    );
    let sudo_dir = tempfile::tempdir().expect("temp dir");
    let (_, output, _) = nobody::sb_as_nobody(
        &["completion", "install"],
        &log_dir,
        sudo_dir.path(),
        sudo,
        &[],
    );
    let args = given(&output);
    assert!(
        !args.iter().any(|arg| arg.starts_with("--invoked-as")),
        "{args:?}"
    );
    assert_eq!(
        args[args.len() - 2..],
        ["completion", "install"],
        "{args:?}"
    );
}

/// The hidden `--invoked-as` is accepted before the command and decides
/// the name: a root run handed `--invoked-as=sb3` installs `sb3`'s files,
/// as the relaunch makes it, and is never offered or shown.
#[test]
fn the_carried_name_names_the_root_runs_files() {
    if !root_gate::requested() {
        return;
    }
    let _spawns = SPAWNS.lock();
    let root = install_root(&["zsh"]);
    let standin = sb_go_stand_in(root.path());
    let real = root.path().join("opt/x/sb");
    std::fs::create_dir_all(real.parent().expect("parent")).expect("dir");
    sb_cli_core::testing::copy_program(&test_build(), &real);
    let sb3 = root.path().join("usr/local/bin/sb3");
    std::os::unix::fs::symlink(&real, &sb3).expect("link");
    // As the relaunch runs it: the real file, the name handed over.
    let output = completion_run_as(
        &real,
        root.path(),
        &["--invoked-as=sb3", "completion", "zsh"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    unchanged(&standin);
    let zsh = std::fs::read_to_string(root.path().join("usr/local/share/zsh/site-functions/_sb3"))
        .expect("sb3's file");
    assert!(zsh.contains(&sb3.display().to_string()), "{zsh}");
    let help = common::sb().arg("--help").output().expect("help");
    assert!(!text(&help.stdout).contains("invoked-as"), "{help:?}");
    let cache = saltbox(TAGS, None);
    let logs = tempfile::tempdir().expect("temp dir");
    let offered = candidates(&request(cache.path(), logs.path(), &["--inv"]));
    assert_eq!(offered, Vec::<String>::new());
}

/// A fact value in [`facts_root`]'s store: never a candidate.
const FACT_SECRET: &str = "not-a-real-token";

/// A Saltbox root whose inventory puts the facts store under it: plex
/// with two instances (one key with a space), teslamate, and a file
/// whose name has a space; every directory 0755 and every file 0640, as
/// Saltbox leaves them (completion spec, decision 15).
fn facts_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    let inventory = dir.path().join("inventories/host_vars");
    std::fs::create_dir_all(&inventory).expect("inventory");
    let facts = dir.path().join("appdata/saltbox");
    std::fs::create_dir_all(&facts).expect("facts");
    for path in [
        dir.path(),
        &dir.path().join("inventories"),
        &inventory,
        &dir.path().join("appdata"),
        &facts,
    ] {
        mode(path, 0o755);
    }
    std::fs::write(
        inventory.join("localhost.yml"),
        format!(
            "server_appdata_path: {}\n",
            dir.path().join("appdata").display()
        ),
    )
    .expect("inventory");
    mode(&inventory.join("localhost.yml"), 0o644);
    for (name, text) in [
        (
            "plex.ini",
            format!(
                "[plex]\ntoken = {FACT_SECRET}\nclient_identifier = c\nwith space = v\n\n[plex-4k]\ntoken = t\n"
            ),
        ),
        (
            "teslamate.ini",
            "[teslamate]\npostgres_password = p\n".to_owned(),
        ),
        ("odd name.ini", "[odd]\nk = v\n".to_owned()),
    ] {
        std::fs::write(facts.join(name), text).expect("fact file");
        mode(&facts.join(name), 0o640);
    }
    dir
}

/// The values of a reply's candidates, flags left out: the text before a
/// description (fish's tab, zsh's colon, bash's two spaces).
fn values(reply: &str) -> Vec<String> {
    reply
        .lines()
        .map(|line| {
            line.split(['\t', ':'])
                .next()
                .unwrap_or_default()
                .split("  ")
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|value| !value.starts_with('-'))
        .collect()
}

/// `sb fact get` and `sb fact list` complete apps, instances and keys from
/// the store in each shell (completion spec, decision 15): the app and the
/// instance read from the earlier words, flags and their values skipped,
/// names with whitespace left out, nothing for an unknown app, and never
/// a value.
#[test]
fn fact_names_complete_in_every_shell() {
    let root = facts_root();
    let cases: &[(&[&str], &[&str])] = &[
        (&["fact", "get", ""], &["plex", "teslamate"]),
        (&["fact", "get", "p"], &["plex"]),
        (&["fact", "get", "plex", ""], &["plex", "plex-4k"]),
        (
            &["fact", "get", "plex", "plex", ""],
            &["client_identifier", "token"],
        ),
        (&["fact", "get", "plex", "plex", "t"], &["token"]),
        (
            &[
                "--color", "never", "fact", "get", "--json", "plex", "plex-4k", "",
            ],
            &["token"],
        ),
        (&["fact", "list", ""], &["plex", "teslamate"]),
        (&["fact", "list", "plex", ""], &["plex", "plex-4k"]),
        (&["fact", "get", "plexx", ""], &[]),
        (&["fact", "get", "plex", "nope", ""], &[]),
    ];
    for shell in ["bash", "zsh", "fish"] {
        for (words, expected) in cases {
            let text = reply(shell, root.path(), words, words.len());
            assert_eq!(values(&text), *expected, "{shell} {words:?}: {text:?}");
            assert!(!text.contains(FACT_SECRET), "{shell} {words:?}: {text:?}");
            // zsh's stub passes no word for an empty one at the end.
            if shell == "zsh" && words.last() == Some(&"") {
                let typed = &words[..words.len() - 1];
                let text = reply(shell, root.path(), typed, words.len());
                assert_eq!(values(&text), *expected, "{shell} {typed:?}: {text:?}");
            }
        }
    }
}

/// A fact request as `nobody`: the directory lists, so the apps come, but
/// the 0640 files don't open, so no instance does; sudo is never called
/// and nothing is logged (completion spec, decision 15: as the calling
/// user).
#[test]
fn fact_completion_runs_as_the_calling_user() {
    if !root_gate::requested() {
        return;
    }
    let root = facts_root();
    let parent = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let log_dir = parent.path().join("logs");
    let sudo = "#!/bin/sh\necho 'sudo was called' >&2\nexit 42\n";
    let saltbox_dir = root.path().display().to_string();
    let env = [
        ("SB_COMPLETE", "fish"),
        ("SB_SALTBOX_DIR", saltbox_dir.as_str()),
    ];
    for (words, expected) in [
        (&["--", "sb", "fact", "get", ""][..], "plex\nteslamate\n"),
        (&["--", "sb", "fact", "get", "plex", "p"], ""),
    ] {
        let sudo_dir = tempfile::tempdir().expect("temp dir");
        let (_, output, _) = nobody::sb_as_nobody(words, &log_dir, sudo_dir.path(), sudo, &env);
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            values(&stdout).concat(),
            expected.replace('\n', ""),
            "{words:?}: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr
                .lines()
                .all(|line| line.starts_with("LLVM Profile Error")),
            "{output:?}"
        );
    }
    assert!(!log_dir.exists(), "an unprivileged run logged");
}
