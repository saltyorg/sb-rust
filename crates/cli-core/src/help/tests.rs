use clap::{Arg, ArgAction};

use super::*;
use crate::theme::{Palette, Profile};

fn sb() -> Command {
    Command::new("sb")
        .about("Saltbox CLI")
        .arg(
            Arg::new("color")
                .long("color")
                .global(true)
                .default_value("auto")
                .help("Controls when to use color"),
        )
        .subcommand(version_args(
            Command::new("version").about("Print Saltbox CLI version"),
        ))
        .subcommand(install_args(
            Command::new("install")
                .about("Runs Ansible playbooks with specified tags")
                .long_about("Runs Ansible playbooks.\n\nTags select what runs."),
        ))
        .subcommand(Command::new("secret").about("Hidden").hide(true))
}

fn version_args(version: Command) -> Command {
    version.arg(
        Arg::new("json")
            .long("json")
            .action(ArgAction::SetTrue)
            .help("Print machine-readable version information"),
    )
}

fn install_args(install: Command) -> Command {
    install
        .arg(Arg::new("tags").value_name("tags").num_args(0..))
        .arg(
            Arg::new("skip-tags")
                .short('s')
                .long("skip-tags")
                .help("Tags to skip"),
        )
}

/// [`sb`] with `version`'s and `install`'s arguments deferred until
/// clap builds them (`Command::defer`, what clap's derive does with
/// `#[command(defer = true)]`).
fn deferred() -> Command {
    Command::new("sb")
        .about("Saltbox CLI")
        .arg(
            Arg::new("color")
                .long("color")
                .global(true)
                .default_value("auto")
                .help("Controls when to use color"),
        )
        .subcommand(
            Command::new("version")
                .about("Print Saltbox CLI version")
                .defer(version_args),
        )
        .subcommand(
            Command::new("install")
                .about("Runs Ansible playbooks with specified tags")
                .long_about("Runs Ansible playbooks.\n\nTags select what runs.")
                .defer(install_args),
        )
        .subcommand(Command::new("secret").about("Hidden").hide(true))
}

/// A command whose arguments are deferred shows the help it would show
/// with them built at once: the parent's hints and the command's own
/// flags, through `apply` and `apply_to`, for `-h`, `--help` and `help`.
#[test]
fn deferred_arguments_read_as_built_ones() {
    let lines: &[&[&str]] = &[
        &["sb", "--help"],
        &["sb", "-h"],
        &["sb", "install", "--help"],
        &["sb", "install", "-h"],
        &["sb", "help", "install"],
        &["sb", "version", "--help"],
    ];
    for line in lines {
        assert_eq!(shown(deferred(), line), shown(sb(), line), "{line:?}");
        let shown_to = |cmd: Command| {
            let path: Vec<String> = line[1..]
                .iter()
                .filter(|word| !word.starts_with('-') && **word != "help")
                .map(ToString::to_string)
                .collect();
            apply_to(cmd, &Theme::plain(), false, MAX_WIDTH, &path)
                .try_get_matches_from(*line)
                .expect_err("help is shown as an error")
                .to_string()
        };
        assert_eq!(shown_to(deferred()), shown_to(sb()), "{line:?}");
    }
}

fn look(theme: &Theme, colour: bool, width: usize) -> Look<'_> {
    Look {
        theme,
        colour,
        width,
    }
}

fn plain(cmd: &Command, path: &str, inherited: &[&Arg]) -> String {
    render(
        cmd,
        path,
        inherited,
        &look(&Theme::plain(), false, MAX_WIDTH),
        false,
    )
}

/// sb-go's layout: about, headings, usage, commands sorted with fang's
/// hints (clap's `help` subcommand listed), flags with defaults and
/// `-h --help`, all in one column; hidden commands left out.
#[test]
fn the_root_follows_sb_gos_format() {
    assert_eq!(
        plain(&sb(), "sb", &[]),
        "  Saltbox CLI\n\n  USAGE\n\n    sb [command] [--flags]\n\n  COMMANDS\n\n    help [command]            Print this message or the help of the given subcommand(s)\n    install [tags] [--flags]  Runs Ansible playbooks with specified tags\n    version [--flags]         Print Saltbox CLI version\n\n  FLAGS\n\n    --color                   Controls when to use color (auto)\n    -h --help                 Help for sb\n"
    );
}

/// A subcommand: its long about (indented), its usage with arguments
/// and `[--flags]`, its own flags plus the inherited global ones.
#[test]
fn a_subcommand_shows_its_long_about_and_inherited_flags() {
    let root = sb();
    let color = root
        .get_arguments()
        .find(|a| a.get_id() == "color")
        .expect("color");
    let install = root.find_subcommand("install").expect("install");
    assert_eq!(
        plain(install, "sb install", &[color]),
        "  Runs Ansible playbooks.\n\n  Tags select what runs.\n\n  USAGE\n\n    sb install [tags] [--flags]\n\n  FLAGS\n\n    --color         Controls when to use color (auto)\n    -h --help       Help for install\n    -s --skip-tags  Tags to skip\n"
    );
}

/// With colour: the usage line sits in a shaded block with a padding
/// row above and below, and every colour is the theme's.
#[test]
fn colour_adds_the_shaded_usage_block() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let text = render(&sb(), "sb", &[], &look(&theme, true, MAX_WIDTH), false);
    let lines: Vec<&str> = text.lines().collect();
    let usage = lines
        .iter()
        .position(|l| l.contains("[command]"))
        .expect("usage line");
    assert!(
        lines[usage - 1].contains("\x1b[48;2;"),
        "{:?}",
        lines[usage - 1]
    );
    assert!(
        lines[usage + 1].contains("\x1b[48;2;"),
        "{:?}",
        lines[usage + 1]
    );
    assert!(
        text.contains("\x1b[1;38;2;") || text.contains("\x1b[1m"),
        "{text:?}"
    );
    for named in 30..=37 {
        assert!(
            !text.contains(&format!("\x1b[{named}m")),
            "named colour in {text:?}"
        );
    }
}

/// `apply` sets every command's help, so clap prints sb's text for
/// `--help` at any level and for `help <command>`.
#[test]
fn apply_replaces_every_commands_help() {
    let mut cmd = apply(sb(), &Theme::plain(), false, MAX_WIDTH);
    let root = cmd.render_help().to_string();
    assert!(root.contains("  USAGE\n"), "{root}");
    let install = cmd
        .find_subcommand_mut("install")
        .expect("install")
        .render_help()
        .to_string();
    assert!(
        install.contains("    sb install [tags] [--flags]\n"),
        "{install}"
    );
    let via_help = apply(sb(), &Theme::plain(), false, MAX_WIDTH)
        .try_get_matches_from(["sb", "help", "version"])
        .expect_err("help is shown as an error")
        .to_string();
    assert!(
        via_help.contains("    sb version [--flags]\n"),
        "{via_help}"
    );
}

/// A command with a flag that has a long help (clap's `Arg::long_help`,
/// <https://docs.rs/clap/4.6.7/clap/struct.Arg.html#method.long_help>).
fn with_long_help() -> Command {
    sb().mut_subcommand("install", |install| {
        install.arg(
            Arg::new("extra-vars")
                .short('e')
                .long("extra-vars")
                .help("Extra variables")
                .long_help("Extra variables\n\nEach value reaches Ansible whole."),
        )
    })
}

/// The help clap prints for `args` once `apply` has run.
fn shown(cmd: Command, args: &[&str]) -> String {
    apply(cmd, &Theme::plain(), false, MAX_WIDTH)
        .try_get_matches_from(args)
        .expect_err("help is shown as an error")
        .to_string()
}

/// A command's `after_long_help` (examples) follows its about on
/// `--help` only, a blank line between, under the about's indent; its
/// `-h --help` row says `--help` shows more, on both.
#[test]
fn a_commands_examples_show_on_help_only() {
    let cmd = || {
        Command::new("sb").subcommand(
            Command::new("install")
                .about("Runs playbooks")
                .after_long_help("Examples:\n  sb install plex  # One tag"),
        )
    };
    let long = shown(cmd(), &["sb", "install", "--help"]);
    assert!(
        long.contains("  Runs playbooks\n\n  Examples:\n    sb install plex  # One tag\n\n  USAGE"),
        "{long}"
    );
    assert!(
        long.contains("Help for install (--help shows more details)"),
        "{long}"
    );
    let short = shown(cmd(), &["sb", "install", "-h"]);
    assert!(!short.contains("Examples:"), "{short}");
    assert!(
        short.contains("Help for install (--help shows more details)"),
        "{short}"
    );
}

/// `--help` shows a flag's long help, its later lines under the help
/// column and its blank line left out (maintainer, 2026-11-14); `-h`
/// shows the short help; `help <command>` is clap's long help, as
/// `--help`.
#[test]
fn long_help_shows_on_help_only() {
    let long = shown(with_long_help(), &["sb", "install", "--help"]);
    assert!(
        long.contains("    -e --extra-vars  Extra variables\n                     Each value reaches Ansible whole.\n"),
        "{long}"
    );
    let short = shown(with_long_help(), &["sb", "install", "-h"]);
    assert!(
        short.contains("    -e --extra-vars  Extra variables\n"),
        "{short}"
    );
    assert!(!short.contains("Each value"), "{short}");
    assert_eq!(
        shown(with_long_help(), &["sb", "help", "install"]),
        long,
        "help <command> is the long help"
    );
    // The rest is the same text.
    assert_eq!(
        long.replace(
            "\n                     Each value reaches Ansible whole.",
            ""
        ),
        short
    );
}

/// A command with a long help hints at it in its help row, in `-h`
/// and `--help` alike (the maintainer, 2026-11-15); one without keeps
/// sb-go's row.
#[test]
fn the_help_row_hints_at_the_long_help() {
    let hint = "    -h --help        Help for install (--help shows more details)\n";
    for args in [["sb", "install", "-h"], ["sb", "install", "--help"]] {
        let help = shown(with_long_help(), &args);
        assert!(help.contains(hint), "{args:?}: {help}");
    }
    let root = shown(with_long_help(), &["sb", "--help"]);
    assert!(root.contains("Help for sb\n"), "{root}");
    assert!(!root.contains("shows more"), "{root}");
    let plain = shown(sb(), &["sb", "install", "--help"]);
    assert!(plain.contains("Help for install\n"), "{plain}");
}

/// A row's indented line wraps under its own indent, and one with a
/// note after a gap of spaces under the note, so an example's command
/// stays whole; a line that fits is untouched, and one whose hang
/// would leave too few columns wraps under the help column.
#[test]
fn an_indented_line_hangs_under_its_indent_or_note() {
    let rows = |help: &str, width: usize| {
        let mut out = String::new();
        write_row(&mut out, "    -e  ", help, 8, width, Style::new());
        out
    };
    let help = "Intro\n  -e one two three four five six seven eight nine ten\n  -e @f.yml   a file relative to the repository it runs in\n  -e fits";
    assert_eq!(
        rows(help, 48),
        concat!(
            "    -e  Intro\n",
            "          -e one two three four five six seven\n",
            "          eight nine ten\n",
            "          -e @f.yml   a file relative to the\n",
            "                      repository it runs in\n",
            "          -e fits\n",
        )
    );
    // 30 columns: the note's hang leaves fewer than 20, the indent's
    // more.
    assert_eq!(
        rows("  -e @f.yml   a file relative to the repository", 38),
        concat!(
            "    -e    -e @f.yml   a file relative\n",
            "          to the repository\n",
        )
    );
    // An unindented line with a gap (two spaces between sentences)
    // isn't an example: it wraps under the help column.
    assert_eq!(
        rows(
            "One sentence ends.  Another one follows it here and more",
            48
        ),
        concat!(
            "    -e  One sentence ends.  Another one follows\n",
            "        it here and more\n",
        )
    );
    // 21 columns: neither hang leaves 20; the help column's text.
    assert_eq!(
        rows("  -e @f.yml   a file relative to the repository", 29),
        concat!(
            "    -e    -e @f.yml   a file\n",
            "        relative to the\n",
            "        repository\n",
        )
    );
}

/// A command with no long help shows one text for `-h`, `--help` and
/// `help <command>`, as before; so does a command whose only long
/// help is in another command.
#[test]
fn without_a_long_help_both_flags_show_one_text() {
    for (cmd, path) in [(sb(), "version"), (with_long_help(), "version")] {
        let long = shown(cmd.clone(), &["sb", path, "--help"]);
        assert_eq!(shown(cmd.clone(), &["sb", path, "-h"]), long);
        assert_eq!(shown(cmd, &["sb", "help", path]), long);
        assert!(long.contains("    sb version [--flags]\n"), "{long}");
    }
    let root = shown(with_long_help(), &["sb", "--help"]);
    assert_eq!(shown(with_long_help(), &["sb", "-h"]), root);
}

/// An inherited flag's long help shows in the subcommand's long help.
#[test]
fn an_inherited_flags_long_help_shows_below() {
    let cmd = sb().mut_arg("color", |color| {
        color.long_help("Controls when to use color\n\nauto, always or never.")
    });
    let long = shown(cmd.clone(), &["sb", "version", "--help"]);
    assert!(long.contains("auto, always or never."), "{long}");
    assert!(!shown(cmd, &["sb", "version", "-h"]).contains("auto, always"));
}

/// The cases sb doesn't have yet but will: a required positional, an
/// argument without a value name (its id), a short-only flag, a hidden
/// argument, and a multi-value default.
#[test]
fn arguments_and_flags_of_every_shape() {
    let cmd = Command::new("generate")
        .about("Generate a completion script")
        .arg(Arg::new("shell").value_name("bash|zsh|fish").required(true))
        .arg(Arg::new("target"))
        .arg(Arg::new("secret").hide(true))
        .arg(
            Arg::new("quiet")
                .short('q')
                .action(ArgAction::SetTrue)
                .help("Say less"),
        )
        .arg(Arg::new("internal").long("internal").hide(true))
        .arg(
            Arg::new("tags")
                .long("tags")
                .num_args(1..)
                .default_values(["a", "b"])
                .help("Tags"),
        );
    assert_eq!(
        plain(&cmd, "sb completion generate", &[]),
        "  Generate a completion script\n\n  USAGE\n\n    sb completion generate <bash|zsh|fish> [target] [--flags]\n\n  FLAGS\n\n    -q         Say less\n    -h --help  Help for generate\n    --tags     Tags (a,b)\n"
    );
}

/// clap's derive names positionals in `SCREAMING_SNAKE` (`TAGS`); sb-go's
/// hints are lower case (`[tags]`, `[branch_name]`).
#[test]
fn derived_value_names_read_as_sb_gos() {
    #[derive(clap::Parser)]
    struct Branch {
        /// Branch to use
        branch_name: Option<String>,
    }
    let cmd = <Branch as clap::CommandFactory>::command().name("branch");
    assert!(
        plain(&cmd, "sb branch", &[]).contains("    sb branch [branch_name] [--flags]\n"),
        "{}",
        plain(&cmd, "sb branch", &[])
    );
}

/// Without clap's help flag or help subcommand, neither is listed.
#[test]
fn switched_off_help_is_not_listed() {
    let cmd = Command::new("sb")
        .about("Saltbox CLI")
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .subcommand(Command::new("version").about("Print Saltbox CLI version"));
    let text = plain(&cmd, "sb", &[]);
    assert!(!text.contains("help"), "{text}");
}

/// Globals reach every depth: a command two levels down lists the
/// root's and its parent's global flags.
#[test]
fn globals_are_inherited_at_every_depth() {
    let cmd = Command::new("sb")
        .about("Saltbox CLI")
        .arg(Arg::new("color").long("color").global(true).help("Colour"))
        .subcommand(
            Command::new("docker")
                .about("Docker")
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .global(true)
                        .action(ArgAction::SetTrue)
                        .help("More"),
                )
                .subcommand(Command::new("ps").about("List containers")),
        );
    let mut cmd = apply(cmd, &Theme::plain(), false, MAX_WIDTH);
    let ps = cmd
        .find_subcommand_mut("docker")
        .and_then(|d| d.find_subcommand_mut("ps"))
        .expect("ps")
        .render_help()
        .to_string();
    assert!(ps.contains("    --color    Colour\n"), "{ps}");
    assert!(ps.contains("    --verbose  More\n"), "{ps}");
    assert!(ps.contains("    sb docker ps [--flags]\n"), "{ps}");
}

/// The `help` row copies clap's own text; this catches clap changing it.
#[test]
fn the_help_row_matches_claps_help_subcommand() {
    let mut cmd = sb();
    cmd.build();
    let about = cmd
        .find_subcommand("help")
        .and_then(Command::get_about)
        .map(ToString::to_string);
    assert_eq!(about.as_deref(), Some(HELP_SUBCOMMAND_ABOUT));
}

/// A hidden flag doesn't earn a command `[--flags]` in the list.
#[test]
fn hidden_flags_dont_count_towards_the_hint() {
    let cmd = Command::new("sb").about("Saltbox CLI").subcommand(
        Command::new("fact")
            .about("Manage facts")
            .arg(Arg::new("debug").long("debug").hide(true)),
    );
    let text = plain(&cmd, "sb", &[]);
    assert!(text.contains("    fact  "), "{text}");
    assert!(!text.contains("fact [--flags]"), "{text}");
}

/// clap's usage paragraph, every line of it, and its pointer to help are
/// left out; tips become `hint:` lines; context lines stay.
#[test]
fn a_parse_error_keeps_claps_message_without_its_usage() {
    let err = clap::Error::raw(
        clap::error::ErrorKind::InvalidValue,
        "invalid value 'x'\n  [possible values: a, b]\n\n  tip: try 'a'\n\nUsage: sb one\n       sb two\n\nFor more information, try '--help'.\n",
    );
    assert_eq!(
        parse_error_block(err, &Theme::plain(), MAX_WIDTH),
        "\n   ERROR \n\n  invalid value 'x'\n\n  [possible values: a, b]\n  hint: try 'a'\n\n"
    );
}

/// With colour the badge sits on a background (the problem colour) and
/// the labels are muted.
#[test]
fn a_parse_error_takes_the_themes_colours() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let err = Command::new("sb")
        .subcommand(Command::new("version"))
        .try_get_matches_from(["sb", "nope"])
        .expect_err("unknown command");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    assert!(
        block.starts_with(&format!(
            "\n  {badge} ERROR {badge:#}\n",
            badge = Style::new()
                .bg_color(theme.color(Role::Problem))
                .fg_color(theme.color(Role::OnAccent))
                .bold()
        )),
        "{block:?}"
    );
    assert!(
        block.contains(&format!("'{}nope", theme.style(Role::Problem))),
        "{block:?}"
    );
    let typo = Command::new("sb")
        .subcommand(Command::new("version"))
        .try_get_matches_from(["sb", "verison"])
        .expect_err("typo");
    let block = parse_error_block(typo, &theme, MAX_WIDTH);
    assert!(
        block.contains(&format!("{}hint:", theme.style(Role::Warn)))
            && block.contains(&format!("'{}version", theme.style(Role::Ok))),
        "{block:?}"
    );
}

fn plain_error(cmd: Command, argv: &[&str]) -> String {
    parse_error_block(
        cmd.try_get_matches_from(argv).expect_err("a parse error"),
        &Theme::plain(),
        MAX_WIDTH,
    )
}

/// clap's real output for the kinds with extra lines, so a clap update
/// that changes their shape fails here: missing arguments, a conflict
/// with several arguments, a missing subcommand and a multi-line usage.
#[test]
fn claps_multi_line_errors_keep_their_lines() {
    let add = Command::new("sb").subcommand(
        Command::new("add")
            .arg(Arg::new("name").required(true))
            .arg(Arg::new("path").required(true)),
    );
    assert_eq!(
        plain_error(add, &["sb", "add"]),
        "\n   ERROR \n\n  the following required arguments were not provided:\n\n  <name>\n  <path>\n\n"
    );
    let flag = |id: &'static str| Arg::new(id).long(id).action(ArgAction::SetTrue);
    let conflict = Command::new("sb")
        .arg(flag("a"))
        .arg(flag("b"))
        .arg(flag("c").conflicts_with_all(["a", "b"]));
    assert_eq!(
        plain_error(conflict, &["sb", "--c", "--a", "--b"]),
        "\n   ERROR \n\n  the argument '--c' cannot be used with:\n\n  --a\n  --b\n\n"
    );
    let required = Command::new("sb")
        .subcommand_required(true)
        .arg(flag("verbose"))
        .subcommand(Command::new("version"));
    assert_eq!(
        plain_error(required, &["sb", "--verbose"]),
        "\n   ERROR \n\n  'sb' requires a subcommand but one was not provided\n\n  [subcommands: version, help]\n\n"
    );
    let two_usages = Command::new("sb")
        .args_conflicts_with_subcommands(true)
        .arg(Arg::new("x").long("x").required(true))
        .subcommand(Command::new("version"));
    assert_eq!(
        plain_error(two_usages, &["sb", "--bogus"]),
        "\n   ERROR \n\n  unexpected argument '--bogus' found\n\n"
    );
}

/// No pointer to help, here with neither clap's help flag nor its help
/// subcommand.
#[test]
fn no_help_flag_means_no_help_line() {
    let cmd = Command::new("sb")
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .action(ArgAction::SetTrue),
        );
    assert_eq!(
        plain_error(cmd, &["sb", "--bogus"]),
        "\n   ERROR \n\n  unexpected argument '--bogus' found\n\n"
    );
}

/// No pointer to help either way, as sb-go (here with clap's help
/// subcommand on and its flag off).
#[test]
fn no_help_pointer_with_only_the_help_subcommand() {
    let cmd = Command::new("sb")
        .disable_help_flag(true)
        .subcommand(Command::new("version"));
    assert_eq!(
        plain_error(cmd, &["sb", "--bogus"]),
        "\n   ERROR \n\n  unexpected argument '--bogus' found\n\n"
    );
}

/// Possible values are green; an error whose first quoted value isn't
/// what the user typed ('sb' requires a subcommand) leaves it uncoloured.
#[test]
fn values_are_green_and_only_typed_values_are_marked() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let (ok, problem) = (theme.style(Role::Ok), theme.style(Role::Problem));
    let bad = Command::new("sb")
        .arg(Arg::new("mode").long("mode").value_parser(["a", "b"]))
        .try_get_matches_from(["sb", "--mode=c"])
        .expect_err("bad value");
    let block = parse_error_block(bad, &theme, MAX_WIDTH);
    assert!(
        block.contains(&format!("'{problem}c{problem:#}'")),
        "{block:?}"
    );
    assert!(
        block.contains(&format!("[possible values: {ok}a{ok:#}, {ok}b{ok:#}]")),
        "{block:?}"
    );
    let missing = Command::new("sb")
        .subcommand_required(true)
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .action(ArgAction::SetTrue),
        )
        .subcommand(Command::new("version"))
        .try_get_matches_from(["sb", "--verbose"])
        .expect_err("missing subcommand");
    let block = parse_error_block(missing, &theme, MAX_WIDTH);
    assert!(block.contains("  'sb' requires a subcommand"), "{block:?}");
}

/// Several similar names read as one question, each candidate green,
/// the best guess first: clap lists them by ascending similarity,
/// most similar last.
#[test]
fn several_suggestions_read_as_one_question() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let ok = theme.style(Role::Ok);
    let err = Command::new("sb")
        .subcommand(Command::new("list"))
        .subcommand(Command::new("install"))
        .try_get_matches_from(["sb", "instal"])
        .expect_err("typo");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    assert!(
        block.contains(&format!(
            "did you mean '{ok}install{ok:#}' or '{ok}list{ok:#}'?"
        )),
        "{block:?}"
    );
    assert!(!block.contains("exist:"), "{block:?}");
}

/// At a narrow width every line wraps at words under its two-column
/// indent, colours kept; a line that fits is left whole.
#[test]
fn a_parse_error_wraps_under_its_indent() {
    let commands = ["reinstall-python", "reinstall-facts", "reinstall-venv"];
    let err = || {
        commands
            .iter()
            .fold(Command::new("sb"), |cmd, name| {
                cmd.subcommand(Command::new(*name))
            })
            .try_get_matches_from(["sb", "reinstall"])
            .expect_err("typo")
    };
    let block = parse_error_block(err(), &Theme::plain(), 40);
    let lines: Vec<&str> = block.lines().collect();
    assert!(lines.iter().all(|line| line.width() <= 40), "{block}");
    let hint = lines
        .iter()
        .position(|line| line.starts_with("  hint: did you mean"))
        .expect("the hint");
    let next = lines[hint + 1];
    assert!(
        next.starts_with("  ") && !next.starts_with("   "),
        "{block}"
    );
    assert_eq!(block.matches("reinstall-").count(), 3, "{block}");
    // Coloured, the codes don't count towards the width.
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let coloured = parse_error_block(err(), &theme, 40);
    let plain = anstream::adapter::strip_str(&coloured).to_string();
    assert!(plain.lines().all(|line| line.width() <= 40), "{plain}");
    assert_eq!(plain, block);
    // Wide, it is one line.
    let wide = parse_error_block(err(), &Theme::plain(), MAX_WIDTH);
    assert!(
        wide.lines()
            .any(|line| line.starts_with("  hint: did you mean 'reinstall-")
                && line.ends_with('?')),
        "{wide}"
    );
}

/// The typed value is coloured whole, apostrophes and all, and a tip's
/// fix only where the tip names one ("use '…'").
#[test]
fn typed_values_with_apostrophes_are_coloured_whole() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let (ok, problem) = (theme.style(Role::Ok), theme.style(Role::Problem));
    let err = Command::new("sb")
        .subcommand(Command::new("version"))
        .try_get_matches_from(["sb", "it's"])
        .expect_err("unknown command");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    assert!(
        block.contains(&format!("'{problem}it's{problem:#}'")),
        "{block:?}"
    );
    let err = Command::new("sb")
        .arg(Arg::new("name"))
        .try_get_matches_from(["sb", "--it's"])
        .expect_err("unknown flag");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    assert!(
        block.contains(&format!("'{problem}--it's{problem:#}'")),
        "{block:?}"
    );
    assert!(
        block.contains(&format!("use '{ok}-- --it's{ok:#}'")),
        "{block:?}"
    );
    let err = Command::new("sb")
        .subcommand(Command::new("version"))
        .try_get_matches_from(["sb", "--", "version"])
        .expect_err("subcommand after --");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    assert!(!block.contains(&format!("{ok}--{ok:#}")), "{block:?}");
}

/// An empty value ("a value is required for …") has nothing typed to
/// colour, so the message stays plain.
#[test]
fn an_empty_value_colours_nothing() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let err = Command::new("sb")
        .arg(Arg::new("mode").long("mode").value_parser(["a", "b"]))
        .try_get_matches_from(["sb", "--mode="])
        .expect_err("empty value");
    let block = parse_error_block(err, &theme, MAX_WIDTH);
    let headline = block.lines().nth(3).expect("headline");
    assert!(!headline.contains('\x1b'), "{block:?}");
}

/// `width`'s rule: the terminal first, then `COLUMNS` (clap's order),
/// else 120; never more than 120 (fang's cap).
#[test]
fn the_width_is_the_terminals_then_columns_capped_at_120() {
    use std::ffi::OsStr;
    assert_eq!(layout_width(Some(80), Some(OsStr::new("100"))), 80);
    assert_eq!(layout_width(Some(200), None), 120);
    assert_eq!(layout_width(Some(119), None), 119);
    assert_eq!(layout_width(None, Some(OsStr::new("100"))), 100);
    assert_eq!(layout_width(None, Some(OsStr::new(" 90 "))), 90);
    assert_eq!(layout_width(None, Some(OsStr::new("121"))), 120);
    assert_eq!(layout_width(Some(0), Some(OsStr::new("90"))), 90);
    for bad in ["", "0", "wide", "-5"] {
        assert_eq!(layout_width(None, Some(OsStr::new(bad))), 120, "{bad:?}");
    }
    assert_eq!(layout_width(None, None), MAX_WIDTH);
    assert_eq!(layout_width(Some(1), None), 1);
}

/// fang wraps the about at the width less its two-space indent:
/// update-venv's about (sb-go's text) at 120 columns, its first line
/// exactly 118; at 60 every line fits.
#[test]
fn the_about_wraps_under_its_indent() {
    let about = "Update the Ansible virtual environment from the current Saltbox checkout and refresh saltbox.fact without updating Git repositories";
    let cmd = Command::new("update-venv")
        .about("Update")
        .long_about(about);
    let at = |width| {
        render(
            &cmd,
            "sb update-venv",
            &[],
            &look(&Theme::plain(), false, width),
            false,
        )
    };
    assert!(
        at(120).starts_with(&format!(
            "  {}\n  repositories\n\n  USAGE\n",
            about.trim_end_matches(" repositories")
        )),
        "{}",
        at(120)
    );
    let narrow = at(60);
    assert!(narrow.lines().all(|l| l.width() <= 60), "{narrow}");
    assert!(
        narrow.starts_with(
            "  Update the Ansible virtual environment from the current\n  Saltbox checkout"
        ),
        "{narrow}"
    );
}

/// The help `args` shows once `apply` has run at `width`.
fn shown_at(cmd: Command, args: &[&str], width: usize) -> String {
    apply(cmd, &Theme::plain(), false, width)
        .try_get_matches_from(args)
        .expect_err("help is shown as an error")
        .to_string()
}

/// Help leads with one blank line, as fang's, with an about or
/// without one (then the USAGE heading comes next).
#[test]
fn help_leads_with_one_blank_line() {
    let bare = Command::new("x").arg(Arg::new("all").long("all").action(clap::ArgAction::SetTrue));
    assert!(
        shown_at(bare, &["x", "--help"], 120).starts_with("\n  USAGE\n\n"),
        "{}",
        shown_at(Command::new("x"), &["x", "--help"], 120)
    );
    assert!(shown_at(sb(), &["sb", "--help"], 120).starts_with("\n  Saltbox CLI\n\n  USAGE\n"));
}

/// A row's text wraps at the width under the help column: a default
/// with its help, a long help's lines each, its blank line left out.
#[test]
fn rows_wrap_under_the_help_column() {
    assert_eq!(
        shown_at(with_long_help(), &["sb", "install", "--help"], 50),
        "\n  Runs Ansible playbooks.\n\n  Tags select what runs.\n\n  USAGE\n\n    sb install [tags] [--flags]\n\n  FLAGS\n\n    --color          Controls when to use color\n                     (auto)\n    -e --extra-vars  Extra variables\n                     Each value reaches Ansible\n                     whole.\n    -h --help        Help for install (--help\n                     shows more details)\n    -s --skip-tags   Tags to skip\n"
    );
    let root = shown_at(sb(), &["sb", "--help"], 60);
    assert!(
        root.contains("    help [command]            Print this message or the help\n                              of the given subcommand(s)\n"),
        "{root}"
    );
    assert!(root.lines().all(|l| l.width() <= 60), "{root}");
    // Wide enough, nothing changes.
    assert_eq!(
        shown_at(with_long_help(), &["sb", "install", "--help"], 120),
        shown(with_long_help(), &["sb", "install", "--help"])
    );
}

/// With colour, each wrapped piece is styled on its own: no row's
/// colour runs into the next row's indent.
#[test]
fn each_wrapped_piece_takes_the_text_style() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let text = theme.style(Role::Text);
    let out = render(
        &with_long_help()
            .find_subcommand("install")
            .expect("install")
            .clone(),
        "sb install",
        &[],
        &look(&theme, true, 50),
        true,
    );
    assert!(
        out.contains(&format!(
            "{text}Each value reaches Ansible{text:#}\n                     {text}whole.{text:#}\n"
        )),
        "{out:?}"
    );
}

/// A word wider than the row breaks at any character, from where it
/// starts (tabled's rule); a terminal too
/// narrow for the help column wraps the text at 20 columns, past the
/// edge, rather than a character a row.
#[test]
fn narrow_rows_keep_twenty_columns() {
    assert_eq!(
        wrapped("see https://docs.example/a/very/long/path/to/a/page", 20),
        [
            "see https://docs.exa",
            "mple/a/very/long/pat",
            "h/to/a/page"
        ]
    );
    let out = shown_at(with_long_help(), &["sb", "install", "--help"], 10);
    assert!(
        out.contains(
            "    --color          Controls when to use\n                     color (auto)\n"
        ),
        "{out}"
    );
}

/// A wrapped line keeps its own indent on its first piece and its own
/// trailing space on its last; the spaces at each break go; a line of
/// spaces only is one empty piece.
#[test]
fn a_wrapped_line_keeps_its_own_ends() {
    assert_eq!(wrapped("  aaaa bbbb cccc ", 8), ["  aaaa", "bbbb", "cccc "]);
    assert_eq!(wrapped(&" ".repeat(30), 8), [""]);
}

/// A row's text writes no blank line: a paragraph break, a line of
/// spaces and a trailing new line are left out; a flag with no help
/// still has its row.
#[test]
fn rows_have_no_blank_lines() {
    let mut out = String::new();
    write_row(
        &mut out,
        "    -x  ",
        "one\n\n   \ntwo\n",
        8,
        120,
        Style::new(),
    );
    assert_eq!(out, "    -x  one\n        two\n");
    let mut out = String::new();
    write_row(&mut out, "    -y  ", "", 8, 120, Style::new());
    assert_eq!(out, "    -y  \n");
}
