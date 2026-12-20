use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// (name, tags, earlier words, current word, candidates).
type TagCase = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static str,
    &'static [&'static str],
);

/// sb-go's `cmd/tag_completion_test.go`, `TestCompleteInstallTags`, case
/// for case.
const TAG_CASES: &[TagCase] = &[
    (
        "sorted unique tags",
        &["sonarr", "plex", "sonarr", "radarr"],
        &[],
        "",
        &["plex", "radarr", "sonarr"],
    ),
    (
        "prefix",
        &["sonarr", "plex", "sabnzbd"],
        &[],
        "so",
        &["sonarr"],
    ),
    (
        "comma prefix",
        &["sonarr", "plex", "radarr"],
        &[],
        "plex,ra",
        &["plex,radarr"],
    ),
    (
        "several commas",
        &["sonarr", "plex", "radarr"],
        &[],
        "plex,radarr,",
        &["plex,radarr,sonarr"],
    ),
    (
        "comma whitespace",
        &["sonarr", "plex", "radarr"],
        &[],
        "plex, so",
        &["plex, sonarr"],
    ),
    (
        "previous arguments and current prefix",
        &["sonarr", "plex", "radarr", "sandbox-plex"],
        &[" plex ,sonarr", "sandbox-plex"],
        "radarr,",
        &[],
    ),
    (
        "repository prefixes are distinct",
        &["plex", "sandbox-plex"],
        &["plex"],
        "",
        &["sandbox-plex"],
    ),
    (
        "shell quoting belongs to adapters",
        &[
            "with space",
            "quote\"tag",
            "apostrophe'tag",
            "$tag",
            "semi;tag",
            "tick`tag",
        ],
        &[],
        "",
        &[
            "$tag",
            "apostrophe'tag",
            "quote\"tag",
            "semi;tag",
            "tick`tag",
            "with space",
        ],
    ),
    (
        "protocol controls and delimiters",
        &[
            "good",
            "\nnew",
            "tab\ttag",
            "null\0tag",
            "del\x7ftag",
            "two,tags",
            "",
            "   ",
        ],
        &[],
        "",
        &["good"],
    ),
    (
        "control in typed prefix",
        &["sonarr"],
        &[],
        "plex\n,so",
        &[],
    ),
    ("raw single quote", &["sonarr"], &[], "'so", &[]),
    ("raw double quote", &["sonarr"], &[], "\"so", &[]),
    (
        "raw single quote before comma",
        &["sonarr"],
        &[],
        "'plex,so",
        &[],
    ),
    (
        "raw double quote before comma",
        &["sonarr"],
        &[],
        "\"plex,so",
        &[],
    ),
    (
        "raw single quote before several commas",
        &["sonarr"],
        &[],
        "'plex,radarr,so",
        &[],
    ),
    (
        "raw double quote before several commas",
        &["sonarr"],
        &[],
        "\"plex,radarr,so",
        &[],
    ),
    ("missing tags", &[], &[], "plex,", &[]),
    ("unmatched prefix", &["sonarr", "plex"], &[], "unknown", &[]),
];

/// Each candidate is a tag in sb's own group, so clap's engine
/// doesn't format the argument's display text into each one; its
/// value is the tag.
#[test]
fn each_candidate_comes_grouped() {
    let candidate = candidate("plex".to_owned());
    assert_eq!(candidate.get_value(), "plex");
    assert_eq!(
        candidate.get_tag().map(ToString::to_string).as_deref(),
        Some(GROUP)
    );
    assert_eq!(candidate.get_help(), None);
}

/// sb-go's cases, [`TAG_CASES`].
#[test]
fn sb_gos_tag_cases() {
    for (name, tags, earlier, current, want) in TAG_CASES {
        assert_eq!(
            candidates(&strings(tags), &strings(earlier), current),
            strings(want),
            "{name}"
        );
    }
}

/// The research's list beyond sb-go's table (completion spec, Testing
/// strategy): a C1 control (Go's `unicode.IsControl` and Rust's
/// `char::is_control` are both Unicode's Cc), Unicode whitespace kept,
/// a tag already earlier in the word, a cached tag with spaces round it.
#[test]
fn controls_whitespace_and_repeats() {
    let tags = strings(&["plex", " sonarr ", "c1\u{85}tag", "radarr"]);
    assert_eq!(
        candidates(&tags, &[], ""),
        strings(&["plex", "radarr", "sonarr"])
    );
    assert_eq!(candidates(&tags, &[], "plex,\u{9f}"), Vec::<String>::new());
    assert_eq!(
        candidates(&tags, &[], "plex,\u{a0}so"),
        strings(&["plex,\u{a0}sonarr"])
    );
    assert_eq!(
        candidates(&tags, &[], "plex,radarr,"),
        strings(&["plex,radarr,sonarr"])
    );
    assert_eq!(
        candidates(&tags, &strings(&["sonarr,plex"]), ""),
        strings(&["radarr"])
    );
}

/// sb-go's `TestCompletionCacheRead`: absent, corrupt and empty caches
/// offer nothing; Saltbox's tags, then Sandbox's with `sandbox-`, mod
/// tags left out, other values and unusable tags skipped; the read
/// changes and creates nothing.
#[test]
fn sb_gos_cache_read_cases() {
    let routing = r#"{
            "ROOT": {"commit": "a", "tags": ["plex", "sonarr"]},
            "APPDATA/sandbox": {"tags": [" radarr ", 42, "sabnzbd", "", " ", "\tbad", "two,tags"]},
            "APPDATA/saltbox_mod": {"commit": "a", "tags": ["custom"]}
        }"#;
    let cases: &[(&str, Option<&str>, &[&str])] = &[
        ("absent", None, &[]),
        ("corrupt", Some("broken JSON"), &[]),
        ("empty", Some("{}"), &[]),
        (
            "repository routing",
            Some(routing),
            &["plex", "sonarr", "sandbox-radarr", "sandbox-sabnzbd"],
        ),
    ];
    for (name, content, want) in cases {
        let root = tempfile::tempdir().expect("temp dir");
        let appdata = tempfile::tempdir().expect("temp dir");
        let path = root.path().join(sb_ansible::CACHE_FILE);
        let content = content.map(|text| {
            text.replace("ROOT", &root.path().display().to_string())
                .replace("APPDATA", &appdata.path().display().to_string())
        });
        if let Some(text) = &content {
            std::fs::write(&path, text).expect("cache");
        }
        assert_eq!(
            cached(root.path(), "", || appdata.path().join("sandbox")),
            strings(want),
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).ok(),
            content,
            "{name}: changed"
        );
        let files = std::fs::read_dir(root.path()).expect("list").count();
        assert_eq!(
            files,
            usize::from(content.is_some()),
            "{name}: created a file"
        );
        assert_eq!(
            std::fs::read_dir(appdata.path()).expect("list").count(),
            0,
            "{name}"
        );
    }
}

/// Only a word that can begin a Sandbox tag asks for Sandbox's checkout,
/// which may read and parse the inventory; the candidates are those from
/// every cached tag.
#[test]
fn only_a_word_that_can_begin_a_sandbox_tag_asks_for_its_checkout() {
    let root = tempfile::tempdir().expect("temp dir");
    let checkout = root.path().join("appdata/sandbox");
    let cache = r#"{
            "ROOT": {"tags": ["plex", " sonarr ", "sab", "sandbox-own", "sandboxed", "Sandbox"]},
            "CHECKOUT": {"tags": ["plex", " radarr ", "sandbox-x"]}
        }"#
    .replace("CHECKOUT", &checkout.display().to_string())
    .replace("ROOT", &root.path().display().to_string());
    std::fs::write(root.path().join(sb_ansible::CACHE_FILE), cache).expect("cache");
    let all = cached(root.path(), "", || checkout.clone());
    for (current, asks) in [
        ("", true),
        ("s", true),
        (" s", true),
        ("sandbox", true),
        ("sandbox-", true),
        ("sandbox-pl", true),
        ("sandbox-zzz", true),
        ("plex,s", true),
        ("plex,", true),
        ("sandbox-plex, sandbox-", true),
        ("pl", false),
        ("so", false),
        ("sandboxe", false),
        ("S", false),
        ("plex,so", false),
        ("sandbox-plex,ra", false),
        ("zzz", false),
    ] {
        let (_, typed) = split(current).expect("a word to complete");
        let mut asked = false;
        let tags = cached(root.path(), typed, || {
            asked = true;
            checkout.clone()
        });
        assert_eq!(asked, asks, "{current:?}");
        assert_eq!(
            candidates(&tags, &[], current),
            candidates(&all, &[], current),
            "{current:?}"
        );
    }
}

/// The words before the current one: after the first `--`, up to the
/// index the bash and zsh stubs pass; without one, all but the last
/// (fish's stub passes the words up to the cursor).
#[test]
fn earlier_words_come_from_the_request() {
    let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    let request = args(&[
        "/usr/local/bin/sb",
        "--",
        "sb",
        "install",
        "plex",
        "so",
        "after",
    ]);
    assert_eq!(
        earlier_words(request.clone(), Some(3)),
        args(&["sb", "install", "plex"])
    );
    assert_eq!(
        earlier_words(request.clone(), None),
        args(&["sb", "install", "plex", "so"])
    );
    assert_eq!(earlier_words(request, Some(99)).len(), 5);
    assert_eq!(
        earlier_words(args(&["sb", "install", "plex"]), None),
        Vec::<OsString>::new()
    );
    assert_eq!(
        earlier_words(args(&["sb", "--"]), None),
        Vec::<OsString>::new()
    );
}

/// A tree with `install`'s tags as sb has them.
fn tree() -> clap::Command {
    clap::Command::new("sb")
        .arg(clap::Arg::new("color").long("color").global(true))
        .subcommand(
            clap::Command::new(INSTALL)
                .arg(clap::Arg::new(TAGS).required(true).num_args(1..))
                .arg(
                    clap::Arg::new("extra-vars")
                        .short('e')
                        .long("extra-vars")
                        .action(clap::ArgAction::Append)
                        .allow_hyphen_values(true),
                )
                .arg(clap::Arg::new("skip-tags").short('s').long("skip-tags")),
        )
        .subcommand(clap::Command::new("list").arg(clap::Arg::new(TAGS)))
}

/// The earlier tags are what clap's parse reads as `install`'s tags: a
/// flag's value isn't one (sb-go's "previous tags with parsed flags"),
/// a missing required tag is no error, another command has none.
#[test]
fn earlier_tags_are_installs_parsed_tags() {
    let words = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "--extra-vars", "sonarr", "plex"])
        ),
        strings(&["plex"])
    );
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "--color", "never", "install", "a,b", "-s", "c", "d"])
        ),
        strings(&["a,b", "d"])
    );
    assert_eq!(
        earlier_tags(tree, &words(&["sb", "install"])),
        Vec::<String>::new()
    );
    assert_eq!(
        earlier_tags(tree, &words(&["sb", "list", "plex"])),
        Vec::<String>::new()
    );
    assert_eq!(
        earlier_tags(tree, &words(&["sb", "install", "--help"])),
        Vec::<String>::new()
    );
    assert_eq!(earlier_tags(tree, &[]), Vec::<String>::new());
}

/// A tree whose build fails the test: what [`earlier_tags`] is given
/// where it must not build one.
fn no_tree() -> clap::Command {
    panic!("no tree is built for this line")
}

/// `sb install <Tab>` and shorter lines hold no word that could be a
/// tag, so no tree is built or line parsed for them; a third word is
/// parsed.
#[test]
fn a_line_of_at_most_two_words_builds_no_tree() {
    let words = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    for line in [&["sb", "install"][..], &["sb"], &[]] {
        assert_eq!(
            earlier_tags(no_tree, &words(line)),
            Vec::<String>::new(),
            "{line:?}"
        );
    }
    assert_eq!(
        earlier_tags(tree, &words(&["sb", "install", "plex"])),
        strings(&["plex"])
    );
}

/// bash's and zsh's stubs pass the words as typed, quotes and all
/// (tests/shells.sh): an earlier tag is read as the shell will pass
/// it, unquoted, as fish's stub already passes it. A word that isn't
/// one quoted word stays as typed.
/// bash splits `--skip-tags=plex` into `--skip-tags`, `=`, `plex`; the
/// words are joined again before the parse, as bash-completion's
/// `_get_comp_words_by_ref -n =` does, so `plex` is the flag's value,
/// not a tag already given; `=` with nothing before it stays.
#[test]
fn a_value_bash_split_off_is_joined_again() {
    let words = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "--skip-tags", "=", "plex", "sonarr"])
        ),
        strings(&["sonarr"])
    );
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "-e", "x", "=", "sonarr", "radarr"])
        ),
        strings(&["radarr"])
    );
    assert_eq!(
        rejoined(&words(&["=", "a", "b", "=", "=", "c", "d", "="])),
        words(&["=", "a", "b==c", "d="])
    );
}

#[test]
fn earlier_tags_are_unquoted() {
    let words = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "\"plex\"", "'a, b'", "c\\,d"])
        ),
        strings(&["plex", "a, b", "c,d"])
    );
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "\"open", "two words", "it's"])
        ),
        strings(&["\"open", "two words", "it's"])
    );
    assert_eq!(
        earlier_tags(
            tree,
            &words(&["sb", "install", "-e", "'x=y z'", "\"plex\""])
        ),
        strings(&["plex"])
    );
}

/// bash splits `--extra-vars=so` at the `=` (`COMP_WORDBREAKS`), so the
/// value comes after a word `=` and clap's engine takes it for a tag:
/// such a word gets none, as sb-go's `--extra-vars=so` case.
#[test]
fn a_value_bash_split_off_gets_no_tags() {
    let words = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(split_off_value(&words(&[
        "sb",
        "install",
        "--extra-vars",
        "="
    ])));
    assert!(!split_off_value(&words(&["sb", "install", "--extra-vars"])));
    assert!(!split_off_value(&words(&["sb", "install", "a=b"])));
    assert!(!split_off_value(&[]));
}
