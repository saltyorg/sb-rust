use super::*;

/// A facts directory: plex with two instances, one of them holding a
/// key with a space and one with a control character, and a file
/// named with a space.
fn store() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    std::fs::write(
        root.join("plex.ini"),
        "[plex]\ntoken = not-a-real-token\nclient_identifier = c\nwith space = x\n\n[plex-4k]\ntoken = t\n",
    )
    .expect("write");
    std::fs::write(
        root.join("teslamate.ini"),
        "[teslamate]\npostgres_password = p\n",
    )
    .expect("write");
    std::fs::write(root.join("bad name.ini"), "[x]\nk = v\n").expect("write");
    (dir, root)
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

#[test]
fn apps_instances_and_keys_come_from_the_store() {
    let (_dir, root) = store();
    assert_eq!(
        names(&root, Want::Apps).map(|n| offered(n, "")),
        Some(strings(&["plex", "teslamate"]))
    );
    assert_eq!(
        names(&root, Want::Instances { app: "plex" }),
        Some(strings(&["plex", "plex-4k"]))
    );
    assert_eq!(
        names(
            &root,
            Want::Keys {
                app: "plex",
                instance: "plex"
            }
        )
        .map(|n| offered(n, "")),
        Some(strings(&["client_identifier", "token"]))
    );
}

#[test]
fn no_value_is_ever_a_candidate() {
    let (_dir, root) = store();
    for want in [
        Want::Apps,
        Want::Instances { app: "plex" },
        Want::Keys {
            app: "plex",
            instance: "plex",
        },
    ] {
        let got = names(&root, want).expect("names");
        assert!(
            !got.iter().any(|n| n.contains("not-a-real-token")),
            "{got:?}"
        );
    }
}

#[test]
fn a_miss_or_an_error_gives_nothing() {
    let (_dir, root) = store();
    assert_eq!(names(&root, Want::Instances { app: "plexx" }), None);
    assert_eq!(
        names(
            &root,
            Want::Keys {
                app: "plex",
                instance: "nope"
            }
        ),
        None
    );
    assert_eq!(names(&root.join("missing"), Want::Apps), None);
    std::fs::write(root.join("broken.ini"), "[broken]\nport = 1\rx\n").expect("write");
    assert_eq!(names(&root, Want::Instances { app: "broken" }), None);
    let link = root.join("link");
    std::os::unix::fs::symlink(&root, &link).expect("symlink");
    assert_eq!(names(&link, Want::Apps), None);
}

#[test]
fn offered_filters_by_prefix_and_drops_odd_names() {
    let names = strings(&[
        "token",
        "tab\tname",
        "sp ace",
        "t\u{1b}x",
        "",
        "token",
        "team",
    ]);
    assert_eq!(offered(names.clone(), "t"), strings(&["team", "token"]));
    assert_eq!(offered(names.clone(), "to"), strings(&["token"]));
    assert_eq!(offered(names, "t\n"), Vec::<String>::new());
}

/// A tree with sb's global `--color` and `fact`'s two subcommands.
fn tree() -> clap::Command {
    let positional = |id: &'static str| clap::Arg::new(id).required(false);
    clap::Command::new("sb")
        .arg(clap::Arg::new("color").long("color").global(true))
        .subcommand(
            clap::Command::new(FACT)
                .subcommand(
                    clap::Command::new("get")
                        .arg(positional(APP))
                        .arg(positional(INSTANCE))
                        .arg(positional(KEY))
                        .arg(clap::Arg::new("json").long("json").num_args(0)),
                )
                .subcommand(
                    clap::Command::new("list")
                        .arg(positional(APP))
                        .arg(positional(INSTANCE)),
                ),
        )
        .subcommand(clap::Command::new("install").arg(positional("tags")))
}

fn words(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn the_earlier_words_give_the_app_and_instance() {
    let some =
        |app: &str, instance: Option<&str>| Some((app.to_owned(), instance.map(ToOwned::to_owned)));
    assert_eq!(
        earlier(tree, &words(&["sb", "fact", "get", "plex"])),
        some("plex", None)
    );
    assert_eq!(
        earlier(
            tree,
            &words(&[
                "sb", "--color", "never", "fact", "get", "--json", "'plex'", "plex-4k"
            ])
        ),
        some("plex", Some("plex-4k"))
    );
    assert_eq!(
        earlier(tree, &words(&["sb", "fact", "list", "plex"])),
        some("plex", None)
    );
    assert_eq!(earlier(tree, &words(&["sb", "fact", "get"])), None);
    assert_eq!(earlier(tree, &words(&["sb", "install", "plex"])), None);
    assert_eq!(earlier(tree, &words(&["sb", "fact"])), None);
}
