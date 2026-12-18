use std::path::Path;

use clap::Parser;

use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// `sb install`'s arguments as clap parses them.
#[derive(clap::Parser)]
struct Install {
    #[command(flatten)]
    args: InstallArgs,
}

fn parse(args: &[&str]) -> InstallArgs {
    Install::try_parse_from(std::iter::once("install").chain(args.iter().copied()))
        .expect("parses")
        .args
}

/// sb-go 0058dbf: words, comma lists and both read the same; spaces
/// trimmed, empties dropped, duplicates kept (sb-go's `TestTagParsing`
/// and `TestEmptyTagHandling`).
#[test]
fn tags_are_joined_split_and_trimmed() {
    let parsed = |args: &[&str]| parse_tags(&strings(args));
    assert_eq!(
        parsed(&["plex", "sonarr"]),
        Ok(strings(&["plex", "sonarr"]))
    );
    assert_eq!(parsed(&["plex,sonarr"]), Ok(strings(&["plex", "sonarr"])));
    assert_eq!(parsed(&["plex, sonarr"]), Ok(strings(&["plex", "sonarr"])));
    assert_eq!(
        parsed(&["  plex  ", "", "   ", " sandbox-tautulli ", ",,"]),
        Ok(strings(&["plex", "sandbox-tautulli"]))
    );
    assert_eq!(
        parsed(&["plex", "plex", "sonarr"]),
        Ok(strings(&["plex", "plex", "sonarr"]))
    );
    assert_eq!(parsed(&["", "  ", "\t", " , "]), Err(NoTags));
    assert_eq!(NoTags.to_string(), "no tags provided");
}

/// `mod-` first, then `sandbox-`, else Saltbox; the prefix stripped
/// once; the order kept (sb-go's `TestTagParsing`).
#[test]
fn tags_route_by_prefix() {
    let routed = Routed::route(&strings(&[
        "plex",
        "sandbox-tautulli",
        "mod-jellyfin",
        "mod-sandbox-x",
        "sandbox-mod-y",
        "sonarr",
    ]));
    assert_eq!(routed.saltbox, strings(&["plex", "sonarr"]));
    assert_eq!(routed.sandbox, strings(&["tautulli", "mod-y"]));
    assert_eq!(routed.saltbox_mod, strings(&["jellyfin", "sandbox-x"]));
    assert_eq!(
        format!("{routed:?}"),
        "Routed { saltbox: 2, sandbox: 2, saltbox_mod: 2 }"
    );
}

/// Saltbox, then mod, then Sandbox; a repository with no tags doesn't
/// run.
#[test]
fn runs_go_saltbox_mod_then_sandbox() {
    let repos = Repos::new(crate::RepoPaths {
        saltbox: Path::new("/s"),
        appdata: Path::new("/a"),
        sandbox: Path::new("/a/sandbox"),
    });
    let routed = Routed::route(&strings(&["sandbox-b", "mod-c", "a"]));
    let runs: Vec<_> = routed
        .runs(&repos)
        .into_iter()
        .map(|(repo, tags)| (repo.kind(), tags.to_vec()))
        .collect();
    assert_eq!(
        runs,
        [
            (crate::Kind::Saltbox, strings(&["a"])),
            (crate::Kind::Mod, strings(&["c"])),
            (crate::Kind::Sandbox, strings(&["b"])),
        ]
    );
    let only_sandbox = Routed::route(&strings(&["sandbox-b"]));
    let runs = only_sandbox.runs(&repos);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0.kind(), crate::Kind::Sandbox);
}

/// The flags as sb-go's: `-e` repeatable and whole, a leading `-`
/// included; `-s` repeatable and comma-split; `-v` counted.
#[test]
fn the_flags_parse_as_sb_gos() {
    let args = parse(&[
        "plex",
        "-e",
        r#"{"a": 1, "b": [2, 3]}"#,
        "-e",
        "-x=1",
        "--extra-vars",
        "--no-cache",
        "-s",
        "a,b",
        "--skip-tags",
        "c",
        "-vv",
        "--verbose",
        "sonarr",
    ]);
    assert_eq!(args.tags, strings(&["plex", "sonarr"]));
    assert_eq!(
        args.extra_vars,
        strings(&[r#"{"a": 1, "b": [2, 3]}"#, "-x=1", "--no-cache"])
    );
    assert!(!args.no_cache, "`-e --no-cache` is a value");
    assert_eq!(args.skip_tags, strings(&["a", "b", "c"]));
    assert_eq!(args.verbose, 3);
    let run = args.run_args();
    assert_eq!(run.extra_vars, args.extra_vars);
    assert_eq!(run.skip_tags, args.skip_tags);
    assert_eq!(run.verbose, 3);
    assert_eq!(
        format!("{args:?}"),
        "InstallArgs { tags: 2, extra_vars: 3, skip_tags: 3, verbose: 3, \
         no_cache: false, force_disk_full: false }"
    );

    let flags = parse(&["plex", "--no-cache", "--force-disk-full"]);
    assert!(flags.no_cache && flags.force_disk_full);
    assert_eq!(flags.verbose, 0);
    let bare = Install::try_parse_from(["install"]).err().expect("no tags");
    assert_eq!(bare.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

/// `-e`'s help is sb-go's; its long help adds how values are passed
/// (spec, `sb install`).
#[test]
fn extra_vars_help_is_sb_gos_and_its_long_help_adds_the_rule() {
    use clap::CommandFactory;
    let cmd = Install::command();
    let arg = cmd
        .get_arguments()
        .find(|arg| arg.get_id() == "extra_vars")
        .expect("-e");
    assert_eq!(
        arg.get_help().map(ToString::to_string).as_deref(),
        Some("Extra variables to pass to Ansible")
    );
    let long = arg.get_long_help().map_or_default(ToString::to_string);
    assert!(
        long.ends_with("Repeat -e for more; later values win."),
        "{long}"
    );
    assert!(long.contains("\n  -e @vars.yml         a YAML/JSON file, relative to the repository the playbook runs in\n"), "{long}");
    let hidden = cmd
        .get_arguments()
        .find(|arg| arg.get_id() == "force_disk_full")
        .expect("--force-disk-full");
    assert!(hidden.is_hide_set());
}
