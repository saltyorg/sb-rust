use super::*;
use clap_complete::env::EnvCompleter as _;

/// A tree with what sb's has: a shown and a hidden command, a hidden
/// flag and a hidden global `-v`, a shown command's hidden alias, a
/// hidden command's shown flag, and a value with a `:`.
fn tree() -> clap::Command {
    clap::Command::new("t")
        .arg(
            clap::Arg::new("verbose")
                .short('v')
                .long("verbose")
                .global(true)
                .hide(true)
                .action(clap::ArgAction::Count),
        )
        .subcommand(
            clap::Command::new("update")
                .about("Update it")
                .arg(
                    clap::Arg::new("keep")
                        .long("keep")
                        .action(clap::ArgAction::SetTrue)
                        .help("Keep: it\\all"),
                )
                .arg(
                    clap::Arg::new("skip_git")
                        .long("skip-git")
                        .hide(true)
                        .action(clap::ArgAction::SetTrue),
                ),
        )
        .subcommand(
            clap::Command::new("self-update").hide(true).arg(
                clap::Arg::new("yes")
                    .long("yes")
                    .action(clap::ArgAction::SetTrue),
            ),
        )
        .subcommand(
            clap::Command::new("accounts")
                .alias("accounts.yml")
                .about("Accounts"),
        )
        .subcommand(
            clap::Command::new("mode").arg(
                clap::Arg::new("mode")
                    .long("mode")
                    .value_parser(["a:b", "c"]),
            ),
        )
}

/// The values sb's filter leaves for `words` (after `t`), the current
/// word last.
fn values(words: &[&str]) -> Vec<String> {
    let mut cmd = tree();
    cmd.build();
    let args: Vec<OsString> = std::iter::once("t")
        .chain(words.iter().copied())
        .map(OsString::from)
        .collect();
    let index = args.len() - 1;
    let candidates =
        clap_complete::engine::complete(&mut cmd, args.clone(), index, None).expect("complete");
    shown(&cmd, &args, index, candidates)
        .iter()
        .map(|c| c.get_value().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn hidden_commands_and_flags_are_dropped_on_a_prefix() {
    assert_eq!(values(&["self"]), Vec::<String>::new());
    assert_eq!(values(&["self-update"]), Vec::<String>::new());
    assert_eq!(values(&["update", "--skip"]), Vec::<String>::new());
    assert_eq!(values(&["update", "--verb"]), Vec::<String>::new());
    // `-h` and `--help` are one item: the engine keeps the first.
    assert_eq!(values(&["update", "-"]), ["--keep", "-h"]);
    assert_eq!(values(&["u"]), ["update"]);
}

/// On an empty word no flag is offered, as sb-go's cobra completion
/// (spec, difference 6): the commands, values and positionals alone,
/// and nothing where only flags fit, so no shell inserts `--`. A
/// typed `-` gets the flags, a flag's value position its values, and
/// a word after `--` what the engine offers there.
#[test]
fn an_empty_word_gets_no_flags() {
    assert_eq!(values(&[""]), ["accounts", "help", "mode", "update"]);
    assert_eq!(values(&["update", ""]), Vec::<String>::new());
    assert_eq!(values(&["self-update", ""]), Vec::<String>::new());
    assert_eq!(values(&["mode", "--mode", ""]), ["a:b", "c"]);
    assert_eq!(values(&["--", ""]), ["accounts", "help", "mode", "update"]);
    // `-h` and `--help` are one item: the engine keeps the first.
    assert_eq!(values(&["-"]), ["-h"]);
    assert_eq!(values(&["--"]), ["--help"]);
    assert_eq!(values(&["update", "--"]), ["--help", "--keep"]);
}

/// Alphabetical, by the candidate's text (spec, "Every list is in
/// alphabetical order"); the engine's order is by heading and
/// declaration.
#[test]
fn every_list_is_alphabetical() {
    assert_eq!(values(&[""]), ["accounts", "help", "mode", "update"]);
    assert_eq!(values(&["update", "-"]), ["--keep", "-h"]);
    assert_eq!(values(&["mode", "--mode", ""]), ["a:b", "c"]);
}

#[test]
fn what_is_not_a_hidden_item_stays() {
    // A hidden command's own shown flags, once it is named.
    assert_eq!(values(&["self-update", "--"]), ["--help", "--yes"]);
    // A shown command's hidden alias.
    assert_eq!(values(&["accounts."]), ["accounts.yml"]);
    // Shown items, and values.
    assert_eq!(values(&["up"]), ["update"]);
    assert_eq!(values(&["mode", "--mode", ""]), ["a:b", "c"]);
}

/// The engine's walk to the command being completed: subcommands by
/// name, the binary's own name skipped unless the tree has none.
#[test]
fn the_completed_command_is_the_engines() {
    let mut cmd = tree();
    cmd.build();
    let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let words = args(&["t", "update", "--keep", ""]);
    assert_eq!(completed_command(&cmd, &words, 3).get_name(), "update");
    assert_eq!(completed_command(&cmd, &words, 1).get_name(), "t");
    // A word at or after the index doesn't count.
    let words = args(&["t", "update"]);
    assert_eq!(completed_command(&cmd, &words, 1).get_name(), "t");
    let mut bare = tree().no_binary_name(true);
    bare.build();
    let words = args(&["update", ""]);
    assert_eq!(completed_command(&bare, &words, 1).get_name(), "update");
    // A later word is looked up in the command so far: `update` has no
    // `self-update`.
    let words = args(&["t", "update", "self-update", ""]);
    assert_eq!(completed_command(&cmd, &words, 3).get_name(), "update");
}

/// A hidden candidate the engine names some other way stays.
#[test]
fn only_command_and_arg_ids_are_items() {
    let mut cmd = tree();
    cmd.build();
    let hidden = |id: &str| {
        CompletionCandidate::new("x")
            .id(Some(id.to_owned()))
            .hide(true)
    };
    assert!(for_hidden(&cmd, &hidden("command::self-update")));
    assert!(!for_hidden(&cmd, &hidden("command::update")));
    assert!(for_hidden(&cmd, &hidden("arg::verbose")));
    assert!(!for_hidden(&cmd, &hidden("arg::nothing")));
    assert!(!for_hidden(&cmd, &hidden("self-update")));
    assert!(!for_hidden(
        &cmd,
        &CompletionCandidate::new(".file").hide(true)
    ));
    let words: Vec<OsString> = vec!["t".into(), ".f".into()];
    let kept = shown(
        &cmd,
        &words,
        1,
        vec![CompletionCandidate::new(".file").hide(true)],
    );
    assert_eq!(kept.len(), 1);
    // A value starting with `-`, such as a file named `-x`, is no
    // flag: an empty word keeps it, and drops the flag beside it.
    let words: Vec<OsString> = vec!["t".into(), String::new().into()];
    let kept = shown(
        &cmd,
        &words,
        1,
        vec![
            CompletionCandidate::new("-x"),
            CompletionCandidate::new("--help").id(Some("arg::help".to_owned())),
        ],
    );
    let kept: Vec<_> = kept.iter().map(CompletionCandidate::get_value).collect();
    assert_eq!(kept, ["-x"]);
}

/// The reply is clap's adapter's, entry for entry and byte for byte,
/// where nothing hidden is offered (the order aside, and an empty
/// word's flags, which sb drops): the same request through clap's
/// `write_complete` and sb's. The tree has no binary name, so the
/// default index (0, no `_CLAP_COMPLETE_INDEX` in a test's
/// environment) is the first word.
#[test]
fn the_reply_is_claps_format() {
    let requests: &[&[&str]] = &[
        &[""],
        &["u"],
        &["update", "-"],
        &["mode", "--mode", ""],
        &["acc"],
    ];
    for shell in Shell::ALL {
        for words in requests {
            let args: Vec<OsString> = words.iter().map(OsString::from).collect();
            let mut theirs = Vec::new();
            let mut cmd = tree().no_binary_name(true);
            cmd.build();
            shell
                .engine()
                .write_complete(&mut cmd, args.clone(), None, &mut theirs)
                .expect("clap's");
            let mut ours = Vec::new();
            let mut cmd = tree().no_binary_name(true);
            cmd.build();
            shell
                .write_complete(&mut cmd, args, None, &mut ours)
                .expect("sb's");
            // The same entries, each written as clap writes it; sb's
            // in alphabetical order, and on an empty word without
            // clap's flags.
            let current = if shell == Shell::Fish {
                words.last()
            } else {
                words.first()
            };
            let empty = current.is_some_and(|word| word.is_empty());
            let entries = |reply: &[u8]| {
                let mut entries: Vec<String> = String::from_utf8_lossy(reply)
                    .split('\n')
                    .filter(|entry| !(empty && entry.starts_with('-')))
                    .map(ToOwned::to_owned)
                    .collect();
                entries.sort_unstable();
                entries
            };
            assert_eq!(entries(&ours), entries(&theirs), "{shell:?} {words:?}");
        }
    }
}

/// Only bash describes: zsh and fish carry the help in their own
/// format, whatever the variables say; bash describes only on a
/// listing call with a width.
#[test]
fn only_bash_describes_and_only_when_listing() {
    let candidates = [
        CompletionCandidate::new("start").help(Some("Start it".into())),
        CompletionCandidate::new("stop").help(Some("Stop it".into())),
    ];
    let text = |shell, comp_type: &str, columns: Option<&str>| {
        let stub = Stub {
            ifs: Some("|".to_owned()),
            comp_type: Some(comp_type.to_owned()),
            columns: columns.map(ToOwned::to_owned),
        };
        let mut buf = Vec::new();
        respond(shell, &candidates, &stub, &mut buf).expect("memory");
        String::from_utf8(buf).expect("UTF-8")
    };
    assert_eq!(
        text(Shell::Bash, "63", Some("80")),
        "start  (Start it)|stop   (Stop it)"
    );
    assert_eq!(text(Shell::Bash, "9", Some("80")), "start|stop");
    assert_eq!(text(Shell::Bash, "63", None), "start|stop");
    assert_eq!(text(Shell::Bash, "63", Some("wide")), "start|stop");
    assert_eq!(
        text(Shell::Zsh, "63", Some("80")),
        "start:Start it|stop:Stop it"
    );
    assert_eq!(
        text(Shell::Fish, "63", Some("80")),
        "start\tStart it\nstop\tStop it\n"
    );
    let mut buf = Vec::new();
    respond(Shell::Bash, &candidates, &Stub::default(), &mut buf).expect("memory");
    assert_eq!(buf, b"start\nstop");
}

/// The separator and the escaping, written out.
#[test]
fn each_shells_format() {
    let candidates = [
        CompletionCandidate::new("a:b\\c").help(Some("first\\ line\nsecond".into())),
        CompletionCandidate::new("plain"),
    ];
    let text = |shell, ifs| {
        let mut buf = Vec::new();
        format(shell, &candidates, ifs, &mut buf).expect("memory");
        String::from_utf8(buf).expect("UTF-8")
    };
    assert_eq!(text(Shell::Bash, Some("\u{b}")), "a:b\\c\u{b}plain");
    assert_eq!(text(Shell::Bash, None), "a:b\\c\nplain");
    assert_eq!(text(Shell::Zsh, None), "a\\:b\\\\c:first\\\\ line\nplain");
    assert_eq!(
        text(Shell::Fish, Some("\u{b}")),
        "a:b\\c\tfirst\\ line\nplain\n"
    );
}

#[test]
fn requests_are_read_as_claps_adapters_read_them() {
    let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let words = args(&["sb", "up"]);
    assert_eq!(
        request(Shell::Fish, words.clone(), Some("0".into())),
        (words.clone(), 1)
    );
    assert_eq!(
        request(Shell::Bash, words.clone(), Some("1".into())),
        (words.clone(), 1)
    );
    assert_eq!(
        request(Shell::Bash, words.clone(), Some("x".into())),
        (words.clone(), 0)
    );
    assert_eq!(
        request(Shell::Bash, words.clone(), None),
        (words.clone(), 0)
    );
    assert_eq!(
        request(Shell::Bash, words.clone(), Some("2".into())),
        (words.clone(), 2)
    );
    assert_eq!(
        request(Shell::Zsh, words.clone(), Some("2".into())),
        (args(&["sb", "up", ""]), 2)
    );
    assert_eq!(
        request(Shell::Zsh, words.clone(), Some("1".into())),
        (words, 1)
    );
    assert_eq!(request(Shell::Fish, Vec::new(), None), (Vec::new(), 0));
}
