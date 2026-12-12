use super::*;
use crate::announcements::Migration;

fn entry(date: &str, title: &str, message: &str) -> Announcement {
    Announcement {
        date: date.to_owned(),
        title: title.to_owned(),
        message: message.to_owned(),
        ..Announcement::default()
    }
}

fn texts(found: &[Problem]) -> Vec<(usize, &str)> {
    found.iter().map(|p| (p.entry, p.text.as_str())).collect()
}

fn codes(found: &[Problem]) -> Vec<(usize, &'static str)> {
    found.iter().map(|p| (p.entry, p.code)).collect()
}

fn tags(saltbox: &[&str], sandbox: &[&str]) -> Tags {
    let owned = |list: &[&str]| Some(list.iter().map(|t| (*t).to_owned()).collect());
    Tags {
        saltbox: owned(saltbox),
        sandbox: owned(sandbox),
    }
}

/// A good entry has no problem; each rule finds its own, in entry order.
#[test]
fn each_rule_finds_its_problem() {
    let mut gated = entry("2026-03-01", "Gated", "Text.");
    gated.required_folder = "relative/dir".to_owned();
    gated.required_file = "/opt/../etc/file".to_owned();
    let mut migrating = entry("2026-03-02", "Migrating", "Text.");
    migrating.migration = Migration {
        required: true,
        tag: String::new(),
    };
    let entries = [
        entry(
            "2026-01-01",
            "Good",
            "**Fine** with a [link](https://example.com).",
        ),
        entry("", "", " "),
        entry("2026-02-30", "Not a date", "Text."),
        entry("26-01-01", "Short", "Text."),
        gated,
        entry("2026-03-03", "Html", "<b>bold</b> [x][y]"),
        migrating,
        entry("2026-01-01", "Good", "Again."),
    ];
    let found = problems(&entries, Checkout::Saltbox, &Tags::default(), None);
    assert_eq!(
        texts(&found),
        [
            (2, "`date` is missing"),
            (2, "`title` is missing"),
            (2, "`message` is missing"),
            (3, "`date` '2026-02-30' isn't a date as YYYY-MM-DD"),
            (4, "`date` '26-01-01' isn't a date as YYYY-MM-DD"),
            (
                5,
                "`required_folder` is read only by sb-go; use `conditions`"
            ),
            (5, "`required_file` is read only by sb-go; use `conditions`"),
            (6, "`message` has HTML, which sb shows as text: '<b>'"),
            (6, "`message` has HTML, which sb shows as text: '</b>'"),
            (6, "`message` links to '[y]', which it doesn't define"),
            (
                7,
                "`migration.required` is true and `migration.tag` is empty"
            ),
            (8, "same date and title as entry 1"),
        ]
    );
}

/// Each problem carries the code Saltbox's contract gives its rule
/// (`schema/announcements.v1.md`).
#[test]
fn each_rule_carries_its_code() {
    let mut gated = entry("2026-03-01", "Gated", "Text.");
    gated.required_folder = "/a".to_owned();
    let mut migrating = entry("2026-03-02", "Migrating", "Text.");
    migrating.migration = Migration {
        required: true,
        tag: String::new(),
    };
    let mut unknown = entry("2026-03-03", "Unknown key", "Text.");
    unknown.unknown_keys = vec![UnknownKey::Named("condition".to_owned())];
    let entries = [
        entry("", "Missing", "Text."),
        entry("2026-02-30", "Not a date", "Text."),
        gated,
        entry("2026-03-04", "Html", "<b>bold</b> [x][y]"),
        migrating,
        entry("", "Missing", "Text."),
        unknown,
    ];
    let found = problems(&entries, Checkout::Saltbox, &Tags::default(), None);
    assert_eq!(
        codes(&found),
        [
            (1, "ANN-E001"),
            (2, "ANN-E002"),
            (3, "ANN-E010"),
            (4, "ANN-E020"),
            (4, "ANN-E020"),
            (4, "ANN-E021"),
            (5, "ANN-E030"),
            (6, "ANN-E001"),
            (6, "ANN-E003"),
            (7, "ANN-E004"),
        ]
    );
    let known = tags(&["plex"], &[]);
    let mut tagged = entry("2026-04-01", "Tagged", "Text.");
    tagged.migration.tag = "plx".to_owned();
    assert_eq!(
        codes(&problems(&[tagged], Checkout::Saltbox, &known, None)),
        [(1, "ANN-E031")]
    );
    let entries = with_conditions("      - folder_match: \"{appdata}/sonarr\"\n      - nope: x\n");
    assert_eq!(
        codes(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [(1, "ANN-C004")]
    );
    let entries = with_conditions("      - folder_match: \"{appdata}/sonarr\"\n");
    assert_eq!(
        codes(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [(1, "ANN-C040")]
    );
    let saltbox = tempfile::tempdir().expect("saltbox");
    let roles = Roles::saltbox(saltbox.path());
    let entries = with_conditions("      - role: example\n");
    assert_eq!(
        codes(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            Some(&roles)
        )),
        [(1, "ANN-C050")]
    );
}

/// An entry key that isn't one of the contract's is a problem, named
/// once each in the file's order; at run time it is ignored.
#[test]
fn an_unknown_entry_key_is_a_problem() {
    let text = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    \
                message: \"M\"\n    condition:\n      - role: a\n    level: info\n    \
                required_file: \"/a\"\n    \"\\e[31m\": x\n    migration:\n      other: 1\n";
    let entries = crate::announcements::parse_file("a.yml", text).expect("parses");
    assert_eq!(
        entries[0].conditions,
        Conditions::None,
        "not read as conditions"
    );
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [
            (1, "`required_file` is read only by sb-go; use `conditions`"),
            (
                1,
                "`condition` isn't an entry key; the keys are date, title, message, migration \
                 and conditions"
            ),
            (
                1,
                "`level` isn't an entry key; the keys are date, title, message, migration and \
                 conditions"
            ),
            (
                1,
                "`\\u{1b}[31m` isn't an entry key; the keys are date, title, message, migration \
                 and conditions"
            ),
        ]
    );
}

/// A merge key in an entry is unsupported in announcements files, and
/// says so (the maintainer, 2026-12-10): sb doesn't merge it, so what it
/// would bring in is not read. As a value `<<` fails the file instead.
/// Quoted, `"<<"` is an ordinary key, and an unknown one.
#[test]
fn a_merge_key_in_an_entry_is_unsupported() {
    let quoted = "announcements:\n  - \"<<\": x\n    \
                  date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n";
    let entries = crate::announcements::parse_file("a.yml", quoted).expect("parses");
    let found = problems(&entries, Checkout::Saltbox, &Tags::default(), None);
    assert_eq!(
        texts(&found),
        [(
            1,
            "`<<` isn't an entry key; the keys are date, title, message, migration and \
             conditions"
        )]
    );
    assert_eq!(codes(&found), [(1, "ANN-E004")]);
    let tagged = "announcements:\n  - ! '<<': {}\n    \
                  date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n";
    let entries = crate::announcements::parse_file("a.yml", tagged).expect("parses");
    assert_eq!(
        entries[0].unknown_keys,
        [UnknownKey::Merge],
        "`!` resolves it"
    );
    let text = "base: &b\n  title: \"T\"\nannouncements:\n  - <<: *b\n    \
                date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n";
    let entries = crate::announcements::parse_file("a.yml", text).expect("parses");
    let found = problems(&entries, Checkout::Saltbox, &Tags::default(), None);
    assert_eq!(
        texts(&found),
        [(
            1,
            "merge keys (`<<`) aren't supported in announcements files"
        )]
    );
    assert_eq!(codes(&found), [(1, "ANN-E004")]);
}

fn migrating(tag: &str) -> Announcement {
    let mut entry = entry("2026-04-01", "Migrating", "Text.");
    entry.migration = Migration {
        required: true,
        tag: tag.to_owned(),
    };
    entry
}

/// A tag the repository has passes; a near one is "did you mean", the
/// other repository's tag says so, a near one of the other's names it,
/// one near nothing is the base text; Sandbox's own tags are bare.
#[test]
fn the_tag_rule_takes_installs_hints() {
    let known = tags(&["plex", "settings_move"], &["autobrr", "sonarr4k"]);
    let check = |tag: &str, repo: Checkout| {
        problems(&[migrating(tag)], repo, &known, None)
            .into_iter()
            .map(|p| p.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(check("plex", Checkout::Saltbox), Vec::<String>::new());
    assert_eq!(check("autobrr", Checkout::Sandbox), Vec::<String>::new());
    assert_eq!(
        check("plx", Checkout::Saltbox),
        ["`migration.tag` 'plx' isn't one of Saltbox's tags; did you mean 'plex'?"]
    );
    assert_eq!(
        check("autobrr", Checkout::Saltbox),
        ["`migration.tag` 'autobrr' isn't one of Saltbox's tags; it is Sandbox's tag"]
    );
    assert_eq!(
        check("autobr", Checkout::Saltbox),
        ["`migration.tag` 'autobr' isn't one of Saltbox's tags; did you mean Sandbox's 'autobrr'?"]
    );
    assert_eq!(
        check("sonarr4", Checkout::Sandbox),
        ["`migration.tag` 'sonarr4' isn't one of Sandbox's tags; did you mean 'sonarr4k'?"]
    );
    assert_eq!(
        check("plexx", Checkout::Sandbox),
        ["`migration.tag` 'plexx' isn't one of Sandbox's tags; did you mean Saltbox's 'plex'?"]
    );
    assert_eq!(
        check("nothing-like-it", Checkout::Saltbox),
        ["`migration.tag` 'nothing-like-it' isn't one of Saltbox's tags"]
    );
    // Without the repository's tags, no tag is checked.
    assert_eq!(
        problems(
            &[migrating("plx")],
            Checkout::Saltbox,
            &Tags::default(),
            None
        ),
        Vec::new()
    );
}

/// The entry's label: its date and title, or `no date` and `no title`;
/// file text on one line with controls escaped.
#[test]
fn entries_are_labelled() {
    assert_eq!(
        label(3, Some(&entry("2026-01-01", "Hi", ""))),
        "entry 3 (2026-01-01, \"Hi\")"
    );
    assert_eq!(
        label(1, Some(&entry("", "", ""))),
        "entry 1 (no date, no title)"
    );
    assert_eq!(
        label(2, Some(&entry("2026-01-01", "a\nb\u{1b}[31m", ""))),
        "entry 2 (2026-01-01, \"a\\nb\\u{1b}[31m\")"
    );
    assert_eq!(
        label(4, Some(&entry("2026-01-01", "Don't miss \"this\"", ""))),
        "entry 4 (2026-01-01, \"Don't miss \"this\"\")"
    );
    assert_eq!(
        unchecked(Checkout::Sandbox),
        "migration tags not checked: no cached tags for Sandbox at its checkout's commit (sb list caches them)"
    );
}

/// The entries of a file whose one entry has `body` under `conditions:`.
fn with_conditions(body: &str) -> Vec<Announcement> {
    let text = format!(
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n    \
         conditions:\n{body}"
    );
    crate::announcements::parse_file("announcements.yml", &text).unwrap_or_else(|i| panic!("{i:?}"))
}

#[test]
fn an_invalid_condition_is_a_problem_at_its_path() {
    let entries = with_conditions("      - any:\n          - role: a\n          - nope: b\n");
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [(
            1,
            "conditions[0].any[1]: unknown kind `nope`; the kinds are folder, file, \
             folder_match, file_match, role, variable, any, all and not"
        )]
    );
    let entries = with_conditions("      - folder_match: \"/srv/(a\"\n");
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [(
            1,
            "conditions[0].folder_match: `/srv/(a` component `(a` doesn't compile: unclosed group"
        )]
    );
}

#[test]
fn a_pattern_with_no_metacharacters_gets_a_hint() {
    let entries = with_conditions(
        "      - folder_match: \"{appdata}/sonarr-4k\"\n      - not:\n          any:\n            \
         - file_match: \"/srv/a/b\"\n            - file_match: \"/srv/a+\"\n",
    );
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            None
        )),
        [
            (
                1,
                "conditions[0].folder_match: `{appdata}/sonarr-4k` has no metacharacters; use `folder`"
            ),
            (
                1,
                "conditions[1].not.any[0].file_match: `/srv/a/b` has no metacharacters; use `file`"
            ),
        ]
    );
}

/// The file's version problem: its code and text, from the file alone.
fn version(text: &str) -> Option<(&'static str, String)> {
    crate::announcements::parse_checked("a.yml", text)
        .unwrap_or_else(|i| panic!("{i:?}"))
        .version
        .map(|v| (v.code, v.reason))
}

#[test]
fn an_unsupported_version_is_a_file_problem() {
    let text = "schema: 2\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    \
                message: \"M\"\n";
    assert_eq!(
        version(text),
        Some((
            "ANN-F010",
            "the file's `schema: 2` isn't a version sb supports".to_owned()
        ))
    );
    let entries = crate::announcements::parse_file("a.yml", text).expect("parses");
    assert!(
        problems(&entries, Checkout::Saltbox, &Tags::default(), None).is_empty(),
        "not one per entry"
    );
    assert_eq!(
        version("schema: 1\nannouncements:\n  - title: \"T\"\n"),
        None
    );
    assert_eq!(
        version("schema: \"1\"\nannouncements:\n"),
        Some((
            "ANN-F011",
            "the file's `schema:` '1' isn't a version number".to_owned()
        ))
    );
}

/// A file with no entries still has its version problem (the maintainer,
/// 2026-12-10).
#[test]
fn an_unsupported_version_without_entries_is_a_problem() {
    for text in ["schema: 2\nannouncements: []\n", "schema: 2\n"] {
        assert_eq!(
            version(text),
            Some((
                "ANN-F010",
                "the file's `schema: 2` isn't a version sb supports".to_owned()
            )),
            "{text}"
        );
    }
    assert_eq!(version("schema: [1]\n").map(|v| v.0), Some("ANN-F011"));
}

/// A file with no `schema:` key, or version 1, has no version problem.
#[test]
fn a_file_without_a_schema_key_has_no_version_problem() {
    assert_eq!(version("announcements:\n  - title: \"T\"\n"), None);
    assert_eq!(version("schema: 1\nannouncements: []\n"), None);
}

/// The entries of a file whose one entry has `conditions`.
fn conditioned(conditions: &str) -> Vec<Announcement> {
    let text = format!(
        "schema: 1\nannouncements:\n  - date: \"2026-04-01\"\n    title: \"Gated\"\n    \
         message: \"Text.\"\n    conditions:\n{conditions}"
    );
    crate::announcements::parse_file("announcements.yml", &text).expect("parses")
}

#[test]
fn the_role_rule_names_each_role_without_metadata() {
    let saltbox = tempfile::tempdir().expect("saltbox");
    let sandbox = tempfile::tempdir().expect("sandbox");
    let put = |path: std::path::PathBuf, extra: &str| {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(
            path,
            format!("schema: 1\ninstances:\n  single: \"xx\"\n{extra}"),
        )
        .expect("write");
    };
    put(
        saltbox.path().join("roles/sonarr/meta/saltbox_role.yml"),
        "",
    );
    put(
        saltbox.path().join("roles_retired/delugevpn.yml"),
        "retired: \"2027-01-10\"\n",
    );
    put(
        sandbox.path().join("roles/example/meta/saltbox_role.yml"),
        "",
    );
    let entries = conditioned(
        "      - any:\n          - role: sonarr\n          - role: delugevpn\n          \
         - role: example\n          - not:\n              folder: \"{role:plex}/x\"\n",
    );
    let saltbox_roles = Roles::saltbox(saltbox.path());
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Saltbox,
            &Tags::default(),
            Some(&saltbox_roles)
        )),
        [
            (
                1,
                "conditions[0].any[2].role: `role` 'example' has no metadata sb can read; \
                 the entry is shown to everyone running sb"
            ),
            (
                1,
                "conditions[0].any[3].not.folder: `role` 'plex' has no metadata sb can read; \
                 the entry is shown to everyone running sb"
            ),
        ]
    );
    let sandbox_roles = Roles::sandbox(sandbox.path(), saltbox.path());
    assert_eq!(
        texts(&problems(
            &entries,
            Checkout::Sandbox,
            &Tags::default(),
            Some(&sandbox_roles)
        )),
        [(
            1,
            "conditions[0].any[3].not.folder: `role` 'plex' has no metadata sb can read; \
             the entry is shown to everyone running sb"
        )],
        "Sandbox's entries see Sandbox's roles, then Saltbox's"
    );
    assert!(
        problems(&entries, Checkout::Saltbox, &Tags::default(), None).is_empty(),
        "no rule for a file that isn't a checkout's own"
    );
}
