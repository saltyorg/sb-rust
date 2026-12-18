use super::*;
use clap::{ColorChoice, CommandFactory, Parser, Subcommand};

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    color: Color,
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    Version {
        #[arg(long)]
        json: bool,
    },
    /// Passes its arguments on, like a future ansible pass-through.
    Run {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
}

/// The pre-pass's help, in clap's terms: no arguments (clap shows help
/// for a missing command), the flag anywhere before `--`, with no
/// command too, and the `help` subcommand; not after `--` or past a
/// typo.
#[test]
fn the_pre_pass_says_when_help_is_asked() {
    let help = |args: &[&str]| {
        let all = std::iter::once("sb").chain(args.iter().copied());
        early_read(Cli::command(), all).help
    };
    for args in [
        &[][..],
        &["-h"],
        &["--help"],
        &["version", "--help"],
        &["version", "-h", "--json"],
        &["help"],
        &["help", "version"],
    ] {
        assert!(help(args), "{args:?}");
    }
    for args in [
        &["version"][..],
        &["run", "x", "-h"],
        &["run", "--", "--help"],
        &["bogus", "-h"],
        // A partial parse sets no defaults, the help flag's included.
        &["--color", "bogus"],
    ] {
        assert!(!help(args), "{args:?}");
    }
}

/// A parse that succeeds keeps its matches, help or not; one that
/// fails has none.
#[test]
fn a_final_parse_keeps_its_matches() {
    let read = |args: &[&str]| {
        let all = std::iter::once("sb").chain(args.iter().copied());
        early_read(Cli::command(), all)
    };
    let early = read(&["--color=never", "version", "--json"]);
    let matches = early.matches.expect("final");
    let (name, version) = matches.subcommand().expect("a command");
    assert_eq!(name, "version");
    assert!(version.get_flag("json"));
    std::assert_matches!(read(&["version", "--help"]).matches, Some(_));
    for args in [&["bogus"][..], &["version", "--bogus"], &[]] {
        assert!(read(args).matches.is_none(), "{args:?}");
    }
}

/// Whose help a help line shows: the commands named, after `help`
/// too; the root's for `-h` before a mistake; none known after one,
/// nor on a line that asks for no help.
#[test]
fn the_pre_pass_names_whose_help_is_shown() {
    let path = |args: &[&str]| {
        let all = std::iter::once("sb").chain(args.iter().copied());
        early_read(Cli::command(), all).path
    };
    let names = |names: &[&str]| Some(names.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(path(&["version", "--help"]), names(&["version"]));
    assert_eq!(path(&["help", "version"]), names(&["version"]));
    assert_eq!(path(&["help"]), names(&[]));
    assert_eq!(path(&["-h"]), names(&[]));
    assert_eq!(path(&[]), names(&[]));
    assert_eq!(path(&["-h", "bogus"]), names(&[]));
    assert_eq!(path(&["version", "-h", "--bogus"]), names(&["version"]));
    assert_eq!(path(&["bogus", "-h"]), None);
    assert_eq!(path(&["version"]), None);
    assert_eq!(path(&["version", "--bogus"]), None);
}

#[derive(Parser)]
struct Nested {
    #[command(flatten)]
    color: Color,
    #[command(subcommand)]
    command: Group,
}

#[derive(Subcommand)]
enum Group {
    #[command(subcommand)]
    Docker(Docker),
}

#[derive(Subcommand)]
enum Docker {
    Ps {
        #[arg(long)]
        json: bool,
    },
}

/// After a failed parse, the partial parse ignores an error two
/// commands deep too, though the first parse built the tree, which
/// then hands no setting down (`ignoring_errors`): the help flag
/// before the error still names the nested command.
#[test]
fn a_partial_parse_reads_a_nested_commands_help() {
    let read = |args: &[&str]| {
        let all = std::iter::once("sb").chain(args.iter().copied());
        early_read(Nested::command(), all)
    };
    let early = read(&["docker", "ps", "-h", "--bogus"]);
    assert!(early.help);
    assert_eq!(
        early.path,
        Some(vec!["docker".to_string(), "ps".to_string()])
    );
    let early = read(&["docker", "ps", "--bogus"]);
    assert!(!early.help);
    assert_eq!(early.path, None);
}

fn choice(args: &[&str]) -> ColorChoice {
    let mut all = vec!["sb"];
    all.extend_from_slice(args);
    early_choice(Cli::command(), all).color
}

#[test]
fn the_flag_is_read_wherever_it_is() {
    assert_eq!(choice(&["--color=never", "version"]), ColorChoice::Never);
    assert_eq!(
        choice(&["version", "--color", "always"]),
        ColorChoice::Always
    );
    assert_eq!(
        choice(&["version", "--json", "--color=never"]),
        ColorChoice::Never
    );
}

/// `--help` doesn't stop the pre-pass, before or after the flag.
#[test]
fn help_does_not_hide_the_flag() {
    assert_eq!(choice(&["--help", "--color", "never"]), ColorChoice::Never);
    assert_eq!(choice(&["-h", "--color=always"]), ColorChoice::Always);
    assert_eq!(
        choice(&["version", "--help", "--color=never"]),
        ColorChoice::Never
    );
}

/// After `help` (a usage error in the real parse) the flag is still read,
/// so the error follows it.
#[test]
fn the_help_subcommand_does_not_hide_the_flag() {
    assert_eq!(choice(&["help", "--color=never"]), ColorChoice::Never);
    assert_eq!(
        choice(&["help", "version", "--color", "always"]),
        ColorChoice::Always
    );
}

/// An error before the flag (an unknown option or subcommand) stops the
/// pre-pass; clap's lexer still finds the flag, so the error message
/// follows it too.
#[test]
fn a_parse_error_before_the_flag_does_not_hide_it() {
    assert_eq!(
        choice(&["version", "--bogus", "--color=never"]),
        ColorChoice::Never
    );
    assert_eq!(choice(&["bogus", "--color", "always"]), ColorChoice::Always);
}

/// After `--` nothing is an option, so a `--color` there isn't ours.
#[test]
fn a_flag_after_the_escape_is_not_read() {
    assert_eq!(choice(&["bogus", "--", "--color=never"]), ColorChoice::Auto);
}

/// The lexer matches values as the real parse does, case-sensitively:
/// a value the real parse rejects gives `auto`.
#[test]
fn the_lexer_rejects_what_the_real_parse_rejects() {
    assert_eq!(choice(&["bogus", "--color", "NEVER"]), ColorChoice::Auto);
}

/// A later malformed `--color` (no value) doesn't throw away an earlier
/// one the lexer found.
#[test]
fn a_trailing_flag_without_a_value_keeps_the_earlier_one() {
    assert_eq!(
        choice(&["bogus", "--color=never", "--color"]),
        ColorChoice::Never
    );
}

/// A parse that succeeds is final: a `--color` that belongs to a
/// pass-through's arguments is theirs, not sb's (the lexer never runs).
#[test]
fn a_successful_parse_is_never_second_guessed() {
    assert_eq!(choice(&["run", "foo", "--color=never"]), ColorChoice::Auto);
    assert_eq!(
        choice(&["--color=always", "run", "foo", "--color=never"]),
        ColorChoice::Always
    );
}

/// A bad later value doesn't overwrite a good earlier one the lexer
/// found (only the exit-2 error's colour depends on it).
#[test]
fn a_bad_later_value_keeps_the_earlier_one() {
    assert_eq!(
        choice(&["bogus", "--color=never", "--color=bogus"]),
        ColorChoice::Never
    );
}

#[test]
fn no_or_bad_flag_means_auto() {
    assert_eq!(choice(&["version"]), ColorChoice::Auto);
    assert_eq!(choice(&["--color", "bogus", "version"]), ColorChoice::Auto);
    assert_eq!(choice(&["--color"]), ColorChoice::Auto);
}
