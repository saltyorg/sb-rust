use super::*;

/// A line the pre-pass didn't read as help that clap still answers
/// with help is parsed again with sb's help laid out: the help is the
/// one a line read as help gets.
#[test]
fn help_the_pre_pass_missed_is_still_sbs() {
    let rendered = |help: bool| {
        let args = ["sb", "docker", "--help"].map(std::ffi::OsString::from);
        match parse_from(theme::Profile::Ascii, help, None, args) {
            Err(err) => (err.kind(), err.render().to_string()),
            Ok(_) => panic!("help is no command"),
        }
    };
    let (kind, text) = rendered(false);
    assert_eq!(kind, clap::error::ErrorKind::DisplayHelp);
    assert_eq!((kind, text.clone()), rendered(true));
    assert!(text.contains("  USAGE"), "{text}");
}

/// clap gives every command with subcommands its own `help`
/// subcommand, unless switched off; the colour pre-pass switches it
/// off everywhere and adds a plain one at the root, so `sb <command>
/// help` fails there and is parsed again. A command with clap's `help`
/// and a positional (or external subcommands) would let the pre-pass
/// read `help` as a value, a parse that succeeds and asks for no
/// help, while the real parse shows help: none has both.
#[test]
fn no_command_with_claps_help_subcommand_takes_a_positional() {
    fn walk(cmd: &clap::Command, path: &str, seen: &mut usize) {
        if cmd.has_subcommands() && !cmd.is_disable_help_subcommand_set() {
            *seen += 1;
            let positionals: Vec<_> = own_arguments(cmd)
                .into_iter()
                .filter(clap::Arg::is_positional)
                .collect();
            assert!(positionals.is_empty(), "{path}: {positionals:?}");
            assert!(!cmd.is_allow_external_subcommands_set(), "{path}");
        }
        for sub in cmd.get_subcommands() {
            walk(sub, &format!("{path} {}", sub.get_name()), seen);
        }
    }
    let mut seen = 0;
    walk(&real_tree(theme::Profile::Ascii), "sb", &mut seen);
    // Only the root's today (sb-go's cobra adds one there alone).
    assert!(seen >= 1, "the root at least: {seen}");
}

/// Wherever the pre-pass's parse succeeds on a line that asks for no
/// help, the command read from its matches is the real parse's, field
/// for field. Checked on every command of the tree with each of
/// its flags, and with each word that sets the two parses apart (the
/// help flag and subcommand, a version flag neither has, `--`) at
/// each place.
#[test]
fn the_pre_pass_matches_are_the_real_parses() {
    fn lines(cmd: &clap::Command, path: &[String], out: &mut Vec<Vec<String>>) {
        let mut words: Vec<Vec<String>> =
            vec![vec![], vec!["x".into()], vec!["x".into(), "y".into()]];
        for arg in own_arguments(cmd) {
            let takes = arg.get_num_args().is_none_or(|n| n.takes_values())
                && arg.get_action().takes_values();
            let value = arg
                .get_possible_values()
                .first()
                .map_or_else(|| "x".to_owned(), |v| v.get_name().to_owned());
            if let Some(long) = arg.get_long() {
                words.push(if takes {
                    vec![format!("--{long}"), value.clone()]
                } else {
                    vec![format!("--{long}")]
                });
            }
            if let Some(short) = arg.get_short() {
                words.push(if takes {
                    vec![format!("-{short}"), value.clone()]
                } else {
                    vec![format!("-{short}")]
                });
            }
        }
        let special = [
            "-h",
            "--help",
            "help",
            "-V",
            "--version",
            "--",
            "-v",
            "--color=never",
            "-hv",
        ];
        for word in &words {
            let mut line = path.to_vec();
            line.extend(word.iter().cloned());
            for at in 0..=line.len() {
                for extra in special {
                    let mut with = line.clone();
                    with.insert(at, extra.to_owned());
                    out.push(with);
                }
            }
            out.push(line);
        }
        for sub in cmd.get_subcommands() {
            let mut path = path.to_vec();
            path.push(sub.get_name().to_owned());
            lines(sub, &path, out);
        }
    }
    let real = real_tree(theme::Profile::Ascii);
    let mut all = Vec::new();
    lines(&real, &[], &mut all);
    let mut reused = 0;
    for line in &all {
        let args: Vec<String> = std::iter::once("sb".to_owned())
            .chain(line.iter().cloned())
            .collect();
        let mut early = colour::early_read(verbose::with_flags(Cli::command()), &args);
        let Some(pre) = early.matches.take().filter(|_| !early.help) else {
            continue;
        };
        reused += 1;
        let real = real.clone().try_get_matches_from(&args);
        let real = real.unwrap_or_else(|err| panic!("{line:?}: the real parse fails: {err}"));
        let real = cli_from(&real).expect("the real parse's command");
        let pre = reuse(&mut early_with(pre)).unwrap_or_else(|| panic!("{line:?}: not reused"));
        assert_eq!(format!("{pre:?}"), format!("{real:?}"), "{line:?}");
    }
    assert!(
        reused > 500,
        "lines read from the pre-pass: {reused} of {}",
        all.len()
    );
}

/// A run that needs root hands over to sudo from the pre-pass's
/// command, before the theme: as a user, on a host that runs the
/// command (an unsupported release that `self-update` still runs on
/// included). Root, a command that runs as the user and a host that
/// refuses the command go on, and that refusal is reported later as
/// before; a failed exec is kept for the same place.
#[test]
fn a_run_that_needs_root_hands_over_before_the_theme() {
    let cli = |line: &[&str]| {
        let args = std::iter::once("sb").chain(line.iter().copied());
        reuse(&mut colour::early_read(
            verbose::with_flags(Cli::command()),
            args,
        ))
        .expect("parsed")
    };
    let old = || {
        Err(sb_host::Unsupported::Release {
            found: "20.04".into(),
            supported: "22.04, 24.04".into(),
        })
    };
    let mut called = None;
    let handed = hand_over(
        &cli(&["docker", "ps"]),
        1000,
        || Ok(()),
        |exe, args| {
            called = Some((exe.to_path_buf(), args.to_vec()));
            std::io::Error::other("no sudo")
        },
    );
    assert!(
        matches!(handed, Some(root::RelaunchError::Exec(_))),
        "{handed:?}"
    );
    let (exe, _) = called.expect("exec called");
    assert_eq!(exe, std::env::current_exe().expect("this test's path"));
    let handed = hand_over(&cli(&["self-update"]), 1000, old, |_, _| {
        std::io::Error::other("x")
    });
    assert!(
        handed.is_some(),
        "self-update runs on an unsupported release"
    );
    let never = |_: &std::path::Path, _: &[std::ffi::OsString]| -> std::io::Error {
        panic!("exec must not be called")
    };
    assert!(hand_over(&cli(&["docker", "ps"]), 0, || Ok(()), never).is_none());
    assert!(hand_over(&cli(&["version"]), 1000, || Ok(()), never).is_none());
    assert!(hand_over(&cli(&["docker", "ps"]), 1000, old, never).is_none());
    let not_ubuntu = || Err(sb_host::Unsupported::NotUbuntu("debian".into()));
    assert!(hand_over(&cli(&["self-update"]), 1000, not_ubuntu, never).is_none());
}

/// An [`colour::Early`] holding `matches`, asking for no help.
fn early_with(matches: clap::ArgMatches) -> colour::Early {
    colour::Early {
        color: colour::Color::default(),
        help: false,
        matches: Some(matches),
        path: None,
    }
}

/// Under `ascii` the real parse's tree has clap's plain styles, so
/// what clap still draws itself has no colour; under the other
/// profiles, clap's own.
#[test]
fn the_ascii_tree_draws_in_plain_styles() {
    let styled = |profile| {
        real_tree(profile)
            .render_help()
            .ansi()
            .to_string()
            .contains('\x1b')
    };
    assert!(!styled(theme::Profile::Ascii));
    assert!(styled(theme::Profile::TrueColor));
}

/// The tree's commands by path, outermost first, with each one.
fn commands(cmd: &clap::Command) -> Vec<(String, &clap::Command)> {
    fn walk<'a>(cmd: &'a clap::Command, path: &str, out: &mut Vec<(String, &'a clap::Command)>) {
        out.push((path.to_owned(), cmd));
        for sub in cmd.get_subcommands() {
            walk(sub, &format!("{path} {}", sub.get_name()), out);
        }
    }
    let mut out = Vec::new();
    walk(cmd, cmd.get_name(), &mut out);
    out
}

/// What a command shows of itself but its arguments: its texts, its
/// aliases, whether it is hidden and shown alone.
fn described(cmd: &clap::Command) -> String {
    let text = |text: Option<&clap::builder::StyledStr>| text.map(ToString::to_string);
    format!(
        "{:?}",
        (
            [
                text(cmd.get_about()),
                text(cmd.get_long_about()),
                text(cmd.get_before_help()),
                text(cmd.get_before_long_help()),
                text(cmd.get_after_help()),
                text(cmd.get_after_long_help()),
            ],
            cmd.get_all_aliases().collect::<Vec<_>>(),
            cmd.is_hide_set(),
            cmd.is_arg_required_else_help_set(),
        )
    )
}

/// A deferred command's build adds its arguments and nothing else: no
/// `Args` type's doc comment or attribute replaces the variant's texts
/// (clap applies those after the variant's: the derive reference,
/// `defer`), so the parent's help, the completion descriptions and the
/// command's own help all read the variant's.
#[test]
fn a_deferred_build_adds_only_arguments() {
    for tree in [real_tree(theme::Profile::Ascii), completion_tree()] {
        for (path, cmd) in commands(&tree) {
            let mut built = cmd.clone();
            built.build();
            assert_eq!(described(&built), described(cmd), "{path}");
        }
    }
}

/// Every group's subcommands are in the tree before any build (each
/// group is an enum of its own without `defer`, `DockerGroup`): help
/// lays each out, `verbose` reaches `docker start`, and the error
/// lines' suggestions read their names.
#[test]
fn groups_are_registered_at_once() {
    let unbuilt = real_tree(theme::Profile::Ascii);
    let mut built = real_tree(theme::Profile::Ascii);
    built.build();
    let names = |cmd: &clap::Command| -> Vec<String> {
        cmd.get_subcommands()
            .map(|sub| sub.get_name().to_owned())
            .filter(|name| name != "help")
            .collect()
    };
    let unbuilt: Vec<(String, Vec<String>)> = commands(&unbuilt)
        .into_iter()
        .map(|(path, cmd)| (path, names(cmd)))
        .collect();
    let built: Vec<(String, Vec<String>)> = commands(&built)
        .into_iter()
        .filter(|(path, _)| path != "sb help" && !path.starts_with("sb help "))
        .map(|(path, cmd)| (path, names(cmd)))
        .collect();
    assert_eq!(unbuilt, built);
    assert!(unbuilt.iter().any(|(path, _)| path == "sb docker stop"));
}

/// The completion tree's `install` takes the real tree's arguments:
/// its deferred step is replaced to add the tag completer
/// (`install_with_completer`), so it must stay the derive's. In any
/// order: `mut_arg` moves the tags last, as it did before.
#[test]
fn the_completion_trees_install_has_the_real_arguments() {
    let shape = |tree: &clap::Command| -> std::collections::BTreeSet<String> {
        own_arguments(
            tree.find_subcommand(sb_completion::tags::INSTALL)
                .expect("install"),
        )
        .iter()
        .map(|a| {
            format!(
                "{:?}",
                (a.get_id(), a.get_short(), a.get_long(), a.get_help())
            )
        })
        .collect()
    };
    let real = shape(&real_tree(theme::Profile::Ascii));
    assert!(real.len() > 3, "{real:?}");
    assert_eq!(shape(&completion_tree()), real);
}

/// The pre-pass's tree has no `--force-update`: a line that gives it
/// must fail there, not read it as a value, so `self-update` takes no
/// positional (clap reads an unknown flag as a value only for a
/// positional that takes hyphen values).
#[test]
fn self_update_takes_no_positional() {
    let tree = real_tree(theme::Profile::Ascii);
    let update = tree.find_subcommand("self-update").expect("self-update");
    let arguments = own_arguments(update);
    assert!(arguments.iter().any(|a| a.get_long() == Some("yes")));
    let positionals: Vec<_> = arguments.iter().filter(|a| a.is_positional()).collect();
    assert!(positionals.is_empty(), "{positionals:?}");
    assert!(!update.is_allow_external_subcommands_set());
}

/// A line that asks for help isn't read from the pre-pass, nor is one
/// the pre-pass couldn't parse; any other is, and a build with
/// `--force-update` still reads the flag, from the real parse.
#[test]
fn only_a_final_parse_without_help_is_reused() {
    let early = |line: &[&str]| {
        let args = std::iter::once("sb").chain(line.iter().copied());
        colour::early_read(verbose::with_flags(Cli::command()), args)
    };
    let cli = reuse(&mut early(&["--color=never", "docker", "ps", "--json"])).expect("reused");
    assert!(matches!(cli.color.color, clap::ColorChoice::Never));
    assert!(matches!(cli.command, Command::Docker { .. }));
    assert!(!cli.verbose_given);
    assert!(reuse(&mut early(&["list", "-v"])).is_some_and(|cli| cli.verbose_given));
    assert!(
        reuse(&mut early(&["self-update"])).is_some_and(|cli| !matches!(
            cli.command,
            Command::SelfUpdate {
                force_update: true,
                ..
            }
        ))
    );
    for line in [
        &["--help"][..],
        &["docker"],
        &["help", "docker"],
        &["docker", "help"],
        &["bogus"],
        &["self-update", "--force-update"],
    ] {
        assert!(reuse(&mut early(line)).is_none(), "{line:?}");
    }
    let mut help = early(&["version"]);
    help.help = true;
    assert!(reuse(&mut help).is_none());
}

/// Help laid out for the commands on the line alone reads as help
/// laid out for every command, byte for byte: for each command's
/// `--help`, `-h` and `help <command>`, a group alone, and the help
/// and error lines that mix help with a mistake, in each profile.
#[test]
fn help_for_the_shown_commands_reads_as_help_for_all() {
    fn paths(cmd: &clap::Command, path: &[String], out: &mut Vec<Vec<String>>) {
        out.push(path.to_vec());
        for sub in cmd.get_subcommands() {
            let mut path = path.to_vec();
            path.push(sub.get_name().to_owned());
            paths(sub, &path, out);
        }
    }
    let mut all = Vec::new();
    paths(&real_tree(theme::Profile::Ascii), &[], &mut all);
    let mut lines: Vec<Vec<String>> = Vec::new();
    for path in &all {
        for form in [&["--help"][..], &["-h"], &[]] {
            lines.push([path.clone(), form.iter().map(|w| (*w).to_owned()).collect()].concat());
        }
        lines.push([vec!["help".to_owned()], path.clone()].concat());
    }
    for line in [
        "--color bogus -h",
        "-h --color bogus",
        "list -h --bogus",
        "list --bogus -h",
        "bogus -h",
        "-h bogus",
        "--color never docker",
        "help --color=never",
        "edit help",
        "docker help",
        "-vh",
        "install -vh",
        "list help",
        "docker ps -h",
        "help edit accounts",
        "help bogus",
        "help help",
        "edit accounts.yml -h",
        "help edit accounts.yml",
        // The help flag before a command the line goes on to name,
        // and an error whose suggestions follow the commands' order.
        "-h docker ps",
        "docker -h ps",
        "reinstall- reinstall-venv -h",
        "-h reinstall- reinstall-venv",
        "docker ps --help --json",
        "help docker ps",
        "install --help sonarr",
        "install sonarr -- -h",
    ] {
        lines.push(line.split(' ').map(ToOwned::to_owned).collect());
    }
    let mut laid_out = 0;
    for line in &lines {
        let args: Vec<std::ffi::OsString> = std::iter::once("sb".into())
            .chain(line.iter().map(Into::into))
            .collect();
        let early = colour::early_read(verbose::with_flags(Cli::command()), &args);
        laid_out += usize::from(early.path.is_some());
        for profile in [theme::Profile::Ascii, theme::Profile::TrueColor] {
            let shown =
                |path: Option<&[String]>| match parse_from(profile, early.help, path, args.clone())
                {
                    Ok(_) => None,
                    Err(err) => Some((err.kind(), err.render().ansi().to_string())),
                };
            assert_eq!(
                shown(early.path.as_deref()),
                shown(None),
                "{line:?} {profile:?}"
            );
        }
    }
    assert!(
        laid_out > all.len() * 3,
        "lines laid out in part: {laid_out} of {}",
        lines.len()
    );
}

/// The colour pre-pass reads which lines ask for help, for `parse`:
/// `-h` and `--help` (alone or in a cluster of short flags) before
/// `--`, `help`, bare `sb`, and a command clap shows help for when it's
/// alone. A value that reads `help` is no help.
#[test]
fn the_pre_pass_reads_help() {
    let wanted = |line: &[&str]| {
        let args = std::iter::once("sb").chain(line.iter().copied());
        colour::early_read(verbose::with_flags(Cli::command()), args).help
    };
    for line in [
        &[][..],
        &["--help"],
        &["-h"],
        &["list", "-h"],
        &["list", "--help", "sonarr"],
        &["docker", "ps", "-h"],
        &["help"],
        &["help", "docker"],
        &["docker"],
        &["--color", "never", "docker"],
    ] {
        assert!(wanted(line), "{line:?}");
    }
    for line in [
        &["version"][..],
        &["docker", "ps"],
        &["list", "sonarr"],
        &["list", "help"],
        // Only the root has a `help` subcommand: a usage error.
        &["edit", "help"],
        &["install", "sonarr", "--", "-h"],
        &["install", "--skip-tags", "x"],
        &["bogus"],
        &["--color", "bogus"],
    ] {
        assert!(!wanted(line), "{line:?}");
    }
}

/// No help text sb gives clap holds `{n}`: clap's help template would
/// print it as a new line (cli-core's help module, "What the template
/// way costs"). Checked on the texts `help::apply` sets, every flag and
/// default included, for a build with `--force-update`.
#[test]
fn no_help_text_holds_claps_new_line_variable() {
    fn walk(cmd: &clap::Command, texts: &mut Vec<String>) {
        texts.extend(
            [cmd.get_before_help(), cmd.get_before_long_help()]
                .into_iter()
                .flatten()
                .map(ToString::to_string),
        );
        for sub in cmd.get_subcommands() {
            walk(sub, texts);
        }
    }
    let raw = BuildInfo::from_env("0.1.0", None, None, Channel::None);
    let cmd = help::apply(
        force_update_arg(Cli::command(), &raw),
        &sb_cli_core::theme::Theme::plain(),
        false,
        help::MAX_WIDTH,
    );
    let mut texts = Vec::new();
    walk(&cmd, &mut texts);
    assert!(texts.len() > 10, "the walk sees the tree: {}", texts.len());
    assert!(
        texts.iter().any(|t| t.contains("--force-update")),
        "and the flags added after the derive"
    );
    let found: Vec<&String> = texts.iter().filter(|t| t.contains("{n}")).collect();
    assert!(found.is_empty(), "{found:?}");
}

/// `--force-update` is in the tree only of builds with self-update
/// off: raw builds and those built with it disabled, never a plain
/// release build (sb-go's tree); `self-update` is hidden and needs root.
#[test]
fn force_update_exists_only_where_self_update_is_off() {
    let has_it = |build: &BuildInfo| {
        force_update_arg(Cli::command(), build)
            .find_subcommand("self-update")
            .expect("self-update")
            .get_arguments()
            .any(|arg| arg.get_long() == Some("force-update"))
    };
    let release = BuildInfo::from_env("0.1.0", Some("1.0.0"), None, Channel::Release);
    let beta = BuildInfo::from_env("0.1.0", Some("1.0.0"), None, Channel::Beta);
    let disabled = BuildInfo::from_env("0.1.0", Some("1.0.0"), None, Channel::None);
    let raw = BuildInfo::from_env("0.1.0", None, None, Channel::Release);
    assert!(!has_it(&release));
    assert!(!has_it(&beta));
    assert!(has_it(&disabled));
    assert!(has_it(&raw));
    let cmd = Cli::command();
    assert!(
        cmd.find_subcommand("self-update")
            .expect("self-update")
            .is_hide_set()
    );
    let update = Command::SelfUpdate {
        yes: false,
        channel: None,
        force_update: false,
    };
    assert!(update.needs_root());
    assert_eq!(update.name(), "self-update");
}

/// `--force-update` given is read into the command; not given, or in a
/// build without it, it is false.
#[test]
fn a_given_force_update_is_read() {
    let cmd = force_update_arg(
        Cli::command(),
        &BuildInfo::from_env("0.1.0", None, None, Channel::None),
    );
    let matches = cmd
        .clone()
        .try_get_matches_from(["sb", "self-update", "--force-update"])
        .expect("parsed");
    assert!(forced(&matches));
    let matches = cmd
        .try_get_matches_from(["sb", "self-update", "-y"])
        .expect("parsed");
    assert!(!forced(&matches));
    let matches = Cli::command()
        .try_get_matches_from(["sb", "self-update"])
        .expect("parsed");
    assert!(!forced(&matches));
}

/// `--ignore` is repeatable and comma-separated (cobra's
/// `StringSlice` for any Docker name); names are kept as given, empty
/// ones too (the request drops them), and `start` has none.
#[test]
fn ignore_splits_on_commas_and_repeats() {
    let ignored = |args: &[&str]| match Cli::try_parse_from(args).expect("parses").command {
        Command::Docker(DockerGroup::Docker {
            command: DockerCommand::Stop { ignore, .. } | DockerCommand::Restart { ignore, .. },
        }) => ignore,
        _ => panic!("not stop or restart: {args:?}"),
    };
    assert_eq!(
        ignored(&["sb", "docker", "stop", "--ignore", "a,b", "--ignore", "c"]),
        ["a", "b", "c"]
    );
    assert_eq!(
        ignored(&[
            "sb", "docker", "restart", "--ignore", "a,,b", "--ignore", " c"
        ]),
        ["a", "", "b", " c"]
    );
    assert_eq!(ignored(&["sb", "docker", "stop"]), Vec::<String>::new());
    assert!(Cli::try_parse_from(["sb", "docker", "start", "--ignore", "a"]).is_err());
}

/// An empty `SB_CONFIG` is unset, as an empty `SB_COLOR_PROFILE` is.
#[test]
fn an_empty_sb_config_means_the_real_file() {
    assert_eq!(config_override(None), None);
    assert_eq!(config_override(Some("".into())), None);
    assert_eq!(
        config_override(Some("/x/c.toml".into())),
        Some(std::path::PathBuf::from("/x/c.toml"))
    );
}

#[test]
fn the_log_gets_the_command_name_not_its_arguments() {
    assert_eq!(Command::Version { json: true }.name(), "version");
    let ps = Command::Docker(DockerGroup::Docker {
        command: DockerCommand::Ps { json: true },
    });
    assert_eq!(ps.name(), "docker ps");
    // The ignored names never reach the log's name.
    let secret = || vec!["secret-name".to_string()];
    let stop = Command::Docker(DockerGroup::Docker {
        command: DockerCommand::Stop {
            ignore: secret(),
            json: false,
        },
    });
    assert_eq!(stop.name(), "docker stop");
    let restart = Command::Docker(DockerGroup::Docker {
        command: DockerCommand::Restart {
            ignore: secret(),
            json: true,
        },
    });
    assert_eq!(restart.name(), "docker restart");
    let start = Command::Docker(DockerGroup::Docker {
        command: DockerCommand::Start { json: false },
    });
    assert_eq!(start.name(), "docker start");
}

/// An empty override is unset: an empty `SB_DOCKER_CONTROLLER_URL`
/// can't stand for a controller (nor turn into the real one unseen).
#[test]
fn an_empty_override_is_unset() {
    assert_eq!(set_override(None), None);
    assert_eq!(set_override(Some("".into())), None);
    assert_eq!(
        set_override(Some("http://127.0.0.1:9".into())),
        Some("http://127.0.0.1:9".into())
    );
}

/// `validate-config` reads root's config and logs under its name.
#[test]
fn validate_config_json_is_written_only_for_a_whole_run() {
    let results = sb_config::run::Results::default();
    let document = json_document(true, false, &results).expect("a document");
    assert!(document.starts_with(r#"{"schema":1,"#), "{document}");
    assert_eq!(json_document(true, true, &results), None);
    assert_eq!(json_document(false, false, &results), None);
}

/// docker start/stop/restart's document: only with `--json`, a job
/// asked for and the run not stopped (docker spec, `--json`).
#[test]
fn a_control_document_needs_a_job_and_a_whole_run() {
    let jobs = Vec::new();
    assert_eq!(
        control_document(true, false, sb_docker::control::Command::Start, &jobs),
        None
    );
    let runner_jobs = vec![sb_docker::control::JobRecord {
        action: sb_docker::control::Action::Start,
        id: Some("job-t".into()),
        status: Some(sb_docker::control::JobStatus::Completed),
        outcome: sb_docker::control::JobOutcome::Done,
        error: None,
        containers: Vec::new(),
    }];
    let document = control_document(
        true,
        false,
        sb_docker::control::Command::Start,
        &runner_jobs,
    )
    .expect("a document");
    assert!(
        document.starts_with(r#"{"schema":1,"command":"start","outcome":"done","#),
        "{document}"
    );
    assert_eq!(
        control_document(true, true, sb_docker::control::Command::Start, &runner_jobs),
        None
    );
    assert_eq!(
        control_document(
            false,
            false,
            sb_docker::control::Command::Start,
            &runner_jobs
        ),
        None
    );
}

/// `tests/release_e2e/isolation.rs`'s list of the commands that need root is every
/// command but `version`, `completion` and clap's `help`, and each of
/// them needs root; `version` and `completion generate` don't. (Its
/// check that the tests of those commands ask for the root tests reads
/// the list.)
#[test]
fn isolation_lists_every_command_that_needs_root() {
    // A command's shortest line: each required positional's first value
    // (or `x`), then, where a command is required, its first one's. A
    // required option would fail the parse, loudly.
    fn shortest(cmd: &clap::Command) -> Vec<String> {
        let mut args = vec![cmd.get_name().to_string()];
        for arg in cmd.get_positionals().filter(|arg| arg.is_required_set()) {
            let first = arg
                .get_possible_values()
                .first()
                .map(|v| v.get_name().to_string());
            args.push(first.unwrap_or_else(|| "x".to_string()));
        }
        if cmd.is_subcommand_required_set()
            && let Some(sub) = cmd.get_subcommands().next()
        {
            args.extend(shortest(sub));
        }
        args
    }
    let text = include_str!("../tests/release_e2e/isolation.rs");
    let list = &text[text.find("const ROOT_COMMANDS").expect("the list")..];
    let list = &list[list.find("= [").expect("its start")..list.find("];").expect("its end")];
    let listed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    // Built, as clap asks before its definitions are read: a command
    // declared with `defer` has its arguments only then, and clap's
    // `help` is added
    // (https://docs.rs/clap/4.6.7/clap/struct.Command.html#method.build).
    let mut cli = Cli::command();
    cli.build();
    let mut root: Vec<&str> = cli
        .get_subcommands()
        .map(clap::Command::get_name)
        // `help` is clap's own, added by the build; it relaunches nothing.
        .filter(|name| !["version", "completion", "help"].contains(name))
        .collect();
    root.sort_unstable();
    assert_eq!(
        listed, root,
        "tests/release_e2e/isolation.rs's ROOT_COMMANDS (sorted) differs from sb's commands that need root"
    );
    let needs = |args: &[String]| {
        let line = std::iter::once("sb".to_string()).chain(args.iter().cloned());
        Cli::try_parse_from(line)
            .unwrap_or_else(|e| panic!("sb {args:?}: {e}"))
            .command
            .needs_root()
    };
    for name in &root {
        let sub = cli.find_subcommand(name).expect("a command");
        assert!(
            needs(&shortest(sub)),
            "{name}'s shortest line needs no root: leave it out here and of ROOT_COMMANDS"
        );
    }
    assert!(!needs(&["version".to_string()]));
    assert!(!needs(&[
        "completion".into(),
        "generate".into(),
        "bash".into()
    ]));
}

#[test]
fn validate_config_needs_root() {
    let command = Command::ValidateConfig { json: false };
    assert!(command.needs_root());
    assert_eq!(command.name(), "validate-config");
}

/// Both branch commands change a root-owned checkout and its
/// ownership, and log under sb-go's names.
#[test]
fn branch_commands_need_root_and_log_their_names() {
    for (args, name) in [
        (["sb", "branch", "develop"], "branch"),
        (["sb", "branch-sandbox", "develop"], "branch-sandbox"),
    ] {
        let command = Cli::try_parse_from(args).expect("parses").command;
        assert!(command.needs_root(), "{name}");
        assert_eq!(command.name(), name);
    }
}

/// `sb install` with no tags, `sb docker restart|stop|start` given a
/// name, and sb-go's `sb docker logs` get a hint naming the next
/// command; other errors keep clap's own lines.
#[test]
fn context_hints_name_the_next_command() {
    let block = |args: &[&str]| {
        let err = Cli::command()
            .try_get_matches_from(args)
            .expect_err("a parse error");
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        help::parse_error_block(hinted(err, &args), &theme::Theme::plain(), help::MAX_WIDTH)
    };
    let install = block(&["sb", "install"]);
    assert!(
        install.contains("\n  hint: to see the tags, use 'sb list'\n"),
        "{install}"
    );
    let with_colour = block(&["sb", "--color=never", "install"]);
    assert!(with_colour.contains("use 'sb list'"), "{with_colour}");
    for action in ["restart", "stop", "start"] {
        let docker = block(&["sb", "docker", action, "plex"]);
        assert!(
            docker.contains(&format!(
                "\n  hint: sb docker {action} acts on every Saltbox container; for one \
                 container, use 'docker {action} plex'\n"
            )),
            "{docker}"
        );
    }
    let flag = block(&["sb", "docker", "restart", "--bogus"]);
    assert!(!flag.contains("Saltbox container"), "{flag}");
    // `sb docker logs` is gone (tui decision 1): `sb logs` shows both.
    let sb_logs = "\n  hint: for container logs, use 'sb logs': it shows Saltbox's services \
                   and Docker containers\n";
    for args in [
        &["sb", "docker", "logs"][..],
        &["sb", "--color=never", "docker", "logs", "--help"],
    ] {
        let gone = block(args);
        assert!(gone.contains(sb_logs), "{args:?}: {gone}");
    }
    let unknown = block(&["sb", "docker", "nope"]);
    assert!(!unknown.contains("sb logs"), "{unknown}");
    let elsewhere = block(&["sb", "logs", "logs"]);
    assert!(!elsewhere.contains("hint:"), "{elsewhere}");
    let other = block(&["sb", "version", "plex"]);
    assert!(!other.contains("hint:"), "{other}");
    let docker = block(&["sb", "docker", "ps", "plex"]);
    assert!(!docker.contains("Saltbox container"), "{docker}");
    // After flags and `--color`'s own value, the same.
    let late = block(&["sb", "--color", "never", "docker", "stop", "plex"]);
    assert!(
        late.contains("for one container, use 'docker stop plex'"),
        "{late}"
    );
}

/// A typo's suggestions name each file once, by its subcommand: the
/// hidden file-name aliases (clap suggests every alias) are read as
/// the command they open, the best guess still first.
#[test]
fn suggestions_name_each_command_once() {
    let block = |args: &[&str]| {
        let err = Cli::command()
            .try_get_matches_from(args)
            .expect_err("a parse error");
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        help::parse_error_block(hinted(err, &args), &theme::Theme::plain(), help::MAX_WIDTH)
    };
    let accounts = block(&["sb", "edit", "acounts"]);
    assert!(
        accounts.contains("hint: did you mean 'accounts'?\n"),
        "{accounts}"
    );
    let settings = block(&["sb", "edit", "setings"]);
    assert!(
        settings.contains("hint: did you mean 'settings' or 'adv_settings'?\n"),
        "{settings}"
    );
    let inventory = block(&["sb", "edit", "localhst"]);
    assert!(
        inventory.contains("did you mean 'inventory'?"),
        "{inventory}"
    );
    assert!(!inventory.contains("'localhost'"), "{inventory}");
    // Elsewhere clap's own names stay.
    let version = block(&["sb", "verison"]);
    assert!(version.contains("did you mean 'version'?"), "{version}");
}

/// `sb edit` takes each file's own name, and the inventory's
/// `localhost`, as the subcommand that opens it.
#[test]
fn edit_takes_the_file_names_too() {
    for (name, file) in [
        ("accounts.yml", edit::File::Accounts),
        ("settings.yml", edit::File::Settings),
        ("adv_settings.yml", edit::File::AdvSettings),
        ("backup_config.yml", edit::File::BackupConfig),
        ("hetzner_vlan.yml", edit::File::HetznerVlan),
        ("localhost", edit::File::Inventory),
        ("localhost.yml", edit::File::Inventory),
        ("motd.yml", edit::File::Motd),
        ("providers.yml", edit::File::Providers),
    ] {
        let parsed = Cli::try_parse_from(["sb", "edit", name])
            .unwrap_or_else(|err| panic!("{name}: {err}"))
            .command;
        let Command::Edit(EditGroup::Edit {
            command: Some(command),
            ..
        }) = parsed
        else {
            panic!("{name}: not an edit subcommand");
        };
        assert_eq!(command.file(), file, "{name}");
    }
}

/// Each file's `sb edit` name, as a `Fix with:` line gives it, parses
/// to the subcommand that opens that file.
#[test]
fn each_files_edit_name_opens_it() {
    for file in edit::File::ALL {
        let parsed = Cli::try_parse_from(["sb", "edit", file.command()])
            .expect("parses")
            .command;
        let Command::Edit(EditGroup::Edit {
            command: Some(command),
            ..
        }) = parsed
        else {
            panic!("{}: not an edit subcommand", file.command());
        };
        assert_eq!(command.file(), file, "{}", file.command());
    }
}

/// `edit` needs root and logs each subcommand under its sb-go name,
/// the picker as `edit`.
#[test]
fn edit_needs_root_and_logs_its_file() {
    let edit = |command| {
        Command::Edit(EditGroup::Edit {
            command,
            no_edit_again: false,
        })
    };
    assert!(edit(Some(EditCommand::Settings)).needs_root());
    assert!(edit(None).needs_root());
    assert_eq!(edit(None).name(), "edit");
    assert_eq!(edit(Some(EditCommand::Accounts)).name(), "edit accounts");
    assert_eq!(
        edit(Some(EditCommand::AdvSettings)).name(),
        "edit adv_settings"
    );
    assert_eq!(
        edit(Some(EditCommand::BackupConfig)).name(),
        "edit backup_config"
    );
    assert_eq!(
        edit(Some(EditCommand::HetznerVlan)).name(),
        "edit hetzner_vlan"
    );
    assert_eq!(edit(Some(EditCommand::Settings)).name(), "edit settings");
    assert_eq!(edit(Some(EditCommand::Inventory)).name(), "edit inventory");
    assert_eq!(EditCommand::Inventory.file(), edit::File::Inventory);
}

/// `fact`, `fact get` and `fact list` need root (its files are root's
/// to change; one rule for every command: tui decision 46), take no
/// run lock and log under their names, never their arguments.
#[test]
fn fact_needs_root_and_logs_its_name() {
    let fact = |command| Command::Fact(FactGroup::Fact { command });
    let get = fact(Some(FactCommand::Get {
        app: "plex".into(),
        instance: "plex".into(),
        key: Some("token".into()),
        json: false,
    }));
    let list = fact(Some(FactCommand::List {
        app: Some("plex".into()),
        instance: None,
        json: true,
    }));
    for (command, name) in [(fact(None), "fact"), (get, "fact get"), (list, "fact list")] {
        assert!(command.needs_root(), "{name}");
        assert!(!command.takes_run_lock(), "{name}");
        assert_eq!(command.name(), name);
    }
}

/// `fact get` takes two or three words and `fact list` none to two;
/// a fourth word, or `list`'s third, is a usage error (exit 2).
#[test]
fn fact_subcommands_take_their_words() {
    let parse = |args: &[&str]| Cli::try_parse_from(args).map(|cli| cli.command);
    match parse(&["sb", "fact", "get", "plex", "token"]).expect("parses") {
        Command::Fact(FactGroup::Fact {
            command:
                Some(FactCommand::Get {
                    app,
                    instance,
                    key,
                    json,
                }),
        }) => assert_eq!(
            (app.as_str(), instance.as_str(), key, json),
            ("plex", "token", None, false)
        ),
        other => panic!("{other:?}"),
    }
    match parse(&["sb", "fact", "list", "--json"]).expect("parses") {
        Command::Fact(FactGroup::Fact {
            command:
                Some(FactCommand::List {
                    app,
                    instance,
                    json,
                }),
        }) => assert_eq!((app, instance, json), (None, None, true)),
        other => panic!("{other:?}"),
    }
    for args in [
        &["sb", "fact", "get", "plex"][..],
        &["sb", "fact", "get", "a", "b", "c", "d"],
        &["sb", "fact", "list", "a", "b", "c"],
        &["sb", "fact", "nope"],
    ] {
        let err = parse(args).expect_err("refused");
        assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
    }
}

/// `motd` needs root and logs under its name (motd decision 20).
#[test]
fn motd_needs_root_and_logs_its_name() {
    let motd = Command::Motd(motd::Args::default());
    assert!(motd.needs_root());
    assert_eq!(motd.name(), "motd");
}

/// `logs` reads root's journal and logs under its name.
#[test]
fn logs_needs_root() {
    assert!(Command::Logs.needs_root());
    assert_eq!(Command::Logs.name(), "logs");
}

/// The run lock's commands (cli-core spec, "Run lock"): the ones that
/// change the host take it; motd, which `pam_motd` runs at login, and
/// the read-only and interactive ones never do.
#[test]
fn the_host_changing_commands_take_the_run_lock() {
    let takes = |args: &[&str]| {
        let cli = Cli::try_parse_from(std::iter::once("sb").chain(args.iter().copied()))
            .unwrap_or_else(|err| panic!("{args:?}: {err}"));
        cli.command.takes_run_lock()
    };
    for args in [
        &["install", "plex"][..],
        &["update"],
        &["setup"],
        &["gha"],
        &["branch", "develop"],
        &["branch-sandbox", "develop"],
        &["self-update"],
        &["update-venv"],
        &["reinstall-venv"],
        &["reinstall-python"],
        &["reinstall-facts"],
        &["restore"],
        &["announcements", "preview", "--run-migrations"],
    ] {
        assert!(takes(args), "{args:?}");
    }
    for args in [
        &["motd"][..],
        &["list"],
        &["logs"],
        &["docker", "ps"],
        &["docker", "start"],
        &["docker", "stop"],
        &["docker", "restart"],
        &["validate-config"],
        &["announcements"],
        &["announcements", "preview"],
        &["announcements", "check"],
        &["announcements", "resolve", "sonarr"],
        &["edit", "settings"],
        &["fact"],
        &["bench"],
        &["completion", "install"],
        &["version"],
        &["diag"],
    ] {
        assert!(!takes(args), "{args:?}");
    }
}

/// `diag` runs a playbook as root and logs under its name.
#[test]
fn diag_needs_root() {
    assert!(Command::Diag.needs_root());
    assert_eq!(Command::Diag.name(), "diag");
}

/// `install` runs playbooks as root, and its log name is the
/// command's alone (the run log itself: tests/ansible.rs).
#[test]
fn install_needs_root_and_is_named_without_its_arguments() {
    let install = Cli::try_parse_from(["sb", "install", "plex", "-e", "token=x"])
        .expect("parses")
        .command;
    assert!(install.needs_root());
    assert_eq!(install.name(), "install");
}

#[test]
fn python_env_commands_need_root_and_log_their_names() {
    for (command, name) in [
        (Command::UpdateVenv, "update-venv"),
        (Command::ReinstallVenv, "reinstall-venv"),
        (Command::ReinstallPython, "reinstall-python"),
        (Command::ReinstallFacts, "reinstall-facts"),
        // gha too: without the relaunch, `SUDO_USER` is never set.
        (Command::Gha, "gha"),
    ] {
        assert!(command.needs_root(), "{name}");
        assert_eq!(command.name(), name);
    }
    // setup changes apt, /srv and the Saltbox root (ops assumption 2).
    let setup = Cli::try_parse_from(["sb", "setup"])
        .expect("parses")
        .command;
    assert!(setup.needs_root());
    assert_eq!(setup.name(), "setup");
    // update, apt and the checkouts.
    let update = Cli::try_parse_from(["sb", "update"])
        .expect("parses")
        .command;
    assert!(update.needs_root());
    assert_eq!(update.name(), "update");
}

/// `list` writes the Saltbox checkout's tag cache, as root (ansible
/// spec, success criterion 9).
#[test]
fn list_needs_root() {
    let list = Cli::try_parse_from(["sb", "list", "plex", "-m"])
        .expect("parses")
        .command;
    assert!(list.needs_root());
    assert_eq!(list.name(), "list");
}

/// `docker ps` needs root (cli-core decision 3).
#[test]
fn docker_needs_root() {
    let ps = Command::Docker(DockerGroup::Docker {
        command: DockerCommand::Ps { json: false },
    });
    assert!(ps.needs_root());
}

/// `version` runs as the calling user, with no sudo (spec success
/// criterion 1).
#[test]
fn version_does_not_need_root() {
    assert!(!Command::Version { json: false }.needs_root());
}
