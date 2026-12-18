//! sb-go's `-v/--verbose` on the commands where sb has no verbose mode:
//! accepted and hidden, changing nothing, with a one-line notice on stderr
//! pointing at the run log (the maintainer, 2026-11-18). `install` keeps
//! its own counted `-v` for Ansible, and `setup`'s stays hidden and
//! silent (the served installer passes it); neither is here.
//!
//! Why clap's builder (`Command::mut_subcommand`, as `force_update_arg`),
//! not a derived field on each command: one table holds sb-go's 14
//! commands, checked against sb-go's command tree, without reshaping 14
//! variants (several flatten another crate's arguments). The cost: a
//! parse that skips [`with_flags`] refuses `-v`; `Cli`'s comment says so, and
//! the four parses (the real one, the colour pre-pass, the completion
//! tree and the contract test) all go through it.

/// sb-go's command, its flag's scope (cobra's persistent flags are
/// `global`) and its help text, from tests/fixtures/sb-go-command-tree.tsv:
/// kept as sb-go has them, so the contract test finds each flag.
const COMMANDS: &[(&[&str], bool, &str)] = &[
    (&["announcements"], true, ENABLE),
    (&["docker", "restart"], false, ENABLE),
    (&["docker", "start"], false, ENABLE),
    (&["docker", "stop"], false, ENABLE),
    (&["list"], false, LEVEL),
    (&["motd"], false, LEVEL),
    (&["reinstall-facts"], true, ENABLE),
    (&["reinstall-python"], true, ENABLE),
    (&["reinstall-venv"], true, ENABLE),
    (&["restore"], false, ENABLE),
    (&["self-update"], false, "Enable verbose debug output"),
    (&["update"], true, ENABLE),
    (&["update-venv"], true, ENABLE),
    (&["validate-config"], true, ENABLE),
];

const ENABLE: &str = "Enable verbose output";
const LEVEL: &str = "Increase verbosity level (can be used multiple times, e.g. -vvv)";

/// The flag's id.
const ID: &str = "verbose";

/// `cmd` with the hidden `-v/--verbose` on each of [`COMMANDS`]: counted,
/// so `-vv` parses as sb-go's took it, and read by [`given`] only.
pub(crate) fn with_flags(cmd: clap::Command) -> clap::Command {
    COMMANDS.iter().fold(cmd, |cmd, (path, global, help)| {
        add(cmd, path, *global, help)
    })
}

fn add(cmd: clap::Command, path: &[&str], global: bool, help: &'static str) -> clap::Command {
    match path {
        [] => cmd.arg(
            clap::Arg::new(ID)
                .short('v')
                .long("verbose")
                .action(clap::ArgAction::Count)
                .global(global)
                .hide(true)
                .help(help),
        ),
        [first, rest @ ..] => cmd.mut_subcommand(*first, |sub| add(sub, rest, global, help)),
    }
}

/// Whether the parsed command is one of [`COMMANDS`] and was given `-v`
/// or `--verbose`, once or more (not `install`'s own, nor `setup`'s).
pub(crate) fn given(matches: &clap::ArgMatches) -> bool {
    let mut matches = matches;
    let mut path = Vec::new();
    while let Some((name, sub)) = matches.subcommand() {
        path.push(name);
        matches = sub;
    }
    COMMANDS
        .iter()
        .any(|(command, _, _)| *command == path.as_slice())
        && matches
            .try_get_one::<u8>(ID)
            .ok()
            .flatten()
            .is_some_and(|count| *count > 0)
}

/// The notice for a run given `-v`: where the detail is, this run's place
/// in the run log (`RunLog::pointer`: the file and the run's id, as the
/// error block names it) when there is a log.
pub(crate) fn notice(pointer: Option<&str>) -> String {
    match pointer {
        Some(pointer) => format!("-v isn't needed: sb logs full detail to {pointer}"),
        None => "-v isn't needed: sb has no verbose output".to_owned(),
    }
}

#[cfg(test)]
mod tests;
