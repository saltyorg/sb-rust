use super::*;
use std::path::Path;

fn ansible() -> Ansible {
    Ansible::with_program("/usr/local/bin/ansible-playbook")
}

fn saltbox() -> Repo {
    Repo::saltbox(Path::new("/srv/git/saltbox"))
}

/// `diag`'s command: the playbook's file name and every literal shown.
#[test]
fn diags_command_shows_its_literals() {
    let cmd = ansible().command(&saltbox(), Tags::Literal("diag"), &RunArgs::default());
    assert_eq!(
        cmd.shown(),
        "/usr/local/bin/ansible-playbook saltbox.yml --become --tags=diag"
    );
}

/// Given tags, `-e`, `--skip-tags` and `-v` in sb-go's order, every
/// value shown as given, as sb-go prints them (spec, step 6; decision
/// 17).
#[test]
fn a_full_command_shows_every_value() {
    let tags = ["plex".to_string(), "sonarr".to_string()];
    let args = RunArgs {
        extra_vars: vec![r#"{"a": 1, "b": [2, 3]}"#.into(), "k=v".into()],
        skip_tags: vec!["x".into(), "y".into()],
        verbose: 3,
    };
    let cmd = ansible().command(&saltbox(), Tags::Given(&tags), &args);
    let shown = "/usr/local/bin/ansible-playbook saltbox.yml --become --tags=plex,sonarr \
         --extra-vars={\"a\": 1, \"b\": [2, 3]} --extra-vars=k=v --skip-tags=x,y -vvv";
    assert_eq!(cmd.shown(), shown);
}

/// The tags are one `--tags=<tags>` element, as `--extra-vars` and
/// `--skip-tags` are: a tag starting with `-` is the option's value,
/// never an option of its own.
#[test]
fn a_tag_starting_with_a_dash_is_the_options_value() {
    let tags = ["-v".to_string(), "plex".to_string()];
    let cmd = ansible().command(&saltbox(), Tags::Given(&tags), &RunArgs::default());
    assert_eq!(
        cmd.shown(),
        "/usr/local/bin/ansible-playbook saltbox.yml --become --tags=-v,plex"
    );
}

/// No `-v` element at 0, and the count's `v`s up to clap's 255.
#[test]
fn verbosity_is_one_element_of_its_count() {
    let shown = |verbose| {
        let args = RunArgs {
            verbose,
            ..RunArgs::default()
        };
        ansible()
            .command(&saltbox(), Tags::Literal("diag"), &args)
            .shown()
    };
    assert!(shown(0).ends_with("--tags=diag"));
    assert!(shown(1).ends_with("--tags=diag -v"));
    assert!(shown(4).ends_with("--tags=diag -vvvv"));
    let most = shown(u8::MAX);
    let last = most.rsplit(' ').next().expect("an element");
    assert_eq!(last.len(), 256);
    assert_eq!(last.matches('v').count(), 255);
}

/// Neither the tags nor an `-e` value reach a `Debug` rendering.
#[test]
fn debug_shows_counts_only() {
    let args = RunArgs {
        extra_vars: vec!["shown=never".into()],
        skip_tags: vec!["x".into()],
        verbose: 2,
    };
    assert_eq!(
        format!("{args:?}"),
        "RunArgs { extra_vars: 1, skip_tags: 1, verbose: 2 }"
    );
    let tags = ["secret-tag".to_string()];
    assert_eq!(format!("{:?}", Tags::Given(&tags)), "Given(1 tags)");
    assert_eq!(format!("{:?}", Tags::Literal("diag")), "Literal(\"diag\")");
}
