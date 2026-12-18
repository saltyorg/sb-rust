use clap::CommandFactory;

use super::*;
use crate::Cli;

const SB_GO_TREE: &str = include_str!("../../tests/fixtures/sb-go-command-tree.tsv");

/// The commands are sb-go's that have `-v` but `install` and `setup`,
/// each with sb-go's scope and help.
#[test]
fn the_commands_are_sb_gos_but_install_and_setup() {
    let mut theirs: Vec<String> = SB_GO_TREE
        .lines()
        // Flag lines only: the fixture also has `default` lines
        // (the contract's defaults), whose fourth field is the name too.
        .filter(|line| line.starts_with("flag\t"))
        .filter(|line| line.split('\t').nth(3) == Some("verbose"))
        .filter(|line| {
            !line.starts_with("flag\tsb install\t") && !line.starts_with("flag\tsb setup\t")
        })
        .map(ToString::to_string)
        .collect();
    theirs.sort();
    let mut ours: Vec<String> = COMMANDS
        .iter()
        .map(|(path, global, help)| {
            let scope = if *global { "global" } else { "local" };
            format!(
                "flag\tsb {}\t{scope}\tverbose\tv\tswitch\tfalse\t{help}",
                path.join(" ")
            )
        })
        .collect();
    ours.sort();
    assert_eq!(ours, theirs);
}

/// The leaf command's path, and what it gets from the parse but the
/// flag: each argument's id, where its value came from, and its raw
/// values (not their positions, which the flag shifts).
fn leaf_without_flag(args: &[&str]) -> (String, Vec<String>, bool) {
    let matches = with_flags(Cli::command())
        .try_get_matches_from(args)
        .unwrap_or_else(|err| panic!("{args:?}: {err}"));
    let given = given(&matches);
    let mut leaf = &matches;
    let mut name = String::new();
    while let Some((sub, sub_matches)) = leaf.subcommand() {
        name.push_str(sub);
        name.push(' ');
        leaf = sub_matches;
    }
    let got = leaf
        .ids()
        .filter(|id| id.as_str() != ID)
        .map(|id| {
            let raw: Vec<_> = leaf.get_raw(id.as_str()).into_iter().flatten().collect();
            format!("{id} {:?} {raw:?}", leaf.value_source(id.as_str()))
        })
        .collect();
    (name, got, given)
}

/// Each command takes `-v`, `-vv` and `--verbose`, before or after its
/// other arguments, and gets what it gets without them; only
/// [`given`] sees the flag.
#[test]
fn the_flag_changes_nothing_the_command_gets() {
    for (path, _, _) in COMMANDS {
        let mut plain = vec!["sb"];
        plain.extend_from_slice(path);
        let without = leaf_without_flag(&plain);
        assert!(!without.2, "{path:?}");
        for flag in ["-v", "-vv", "--verbose", "-v -v"] {
            let mut args = plain.clone();
            args.extend(flag.split(' '));
            let with = leaf_without_flag(&args);
            assert_eq!(
                (&with.0, &with.1),
                (&without.0, &without.1),
                "{path:?} {flag}"
            );
            assert!(with.2, "{path:?} {flag}");
        }
    }
    let with = leaf_without_flag(&["sb", "docker", "stop", "-v", "--ignore", "plex"]);
    assert_eq!(with.0, "docker stop ");
    assert!(
        with.1.iter().any(|arg| arg.contains("plex")),
        "{:?}",
        with.1
    );
    assert!(with.2);
}

/// `install` keeps its own counted `-v`, `setup` its hidden one, and a
/// command sb-go gave none still refuses it.
#[test]
fn other_commands_are_left_alone() {
    let cmd = || with_flags(Cli::command());
    let install = cmd()
        .try_get_matches_from(["sb", "install", "plex", "-vv"])
        .expect("install");
    assert!(!given(&install), "install's -v is Ansible's");
    let setup = cmd()
        .try_get_matches_from(["sb", "setup", "-v"])
        .expect("setup");
    assert!(!given(&setup), "setup's -v is silent");
    for args in [
        &["sb", "version", "-v"][..],
        &["sb", "diag", "-v"],
        &["sb", "-v", "update"],
    ] {
        assert!(cmd().try_get_matches_from(args).is_err(), "{args:?}");
    }
}

#[test]
fn the_notice_names_the_log() {
    assert_eq!(
        notice(Some("/var/log/sb/sb.log (run 1a2b)")),
        "-v isn't needed: sb logs full detail to /var/log/sb/sb.log (run 1a2b)"
    );
    assert_eq!(notice(None), "-v isn't needed: sb has no verbose output");
}
