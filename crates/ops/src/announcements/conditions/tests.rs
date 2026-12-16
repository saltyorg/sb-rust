use super::*;
use std::path::Path;

use crate::Checkouts;
use crate::announcements::{Announcement, parse_file};

/// A context whose Saltbox root isn't there: `{appdata}` and roles are
/// unknown.
fn context() -> Context {
    Context::new(&Checkouts::new(
        Path::new("/nonexistent-invented-root"),
        None,
    ))
}

/// The entry list decided with [`context`].
fn decide(list: &[Condition]) -> Decision<'_> {
    super::decide(list, &context(), crate::Checkout::Saltbox)
}

fn applies(repo: crate::Checkout, entry: &Announcement) -> bool {
    crate::announcements::applies(repo, &context(), entry)
}

/// The conditions of the one entry in a file whose entry has `body`
/// under `conditions:` (indented as the entry's keys).
fn conditions(body: &str) -> Conditions {
    let text = format!(
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n    \
         conditions:\n{body}"
    );
    let mut entries = parse_file("announcements.yml", &text).unwrap_or_else(|i| panic!("{i:?}"));
    assert_eq!(entries.len(), 1, "{text}");
    entries.remove(0).conditions
}

fn valid(body: &str) -> Vec<Condition> {
    match conditions(body) {
        Conditions::Valid(list) => list,
        other => panic!("{body}: {other:?}"),
    }
}

/// The problem, as `path: message`.
fn invalid(body: &str) -> String {
    match conditions(body) {
        Conditions::Invalid(problem) => format!("{}: {}", problem.path, problem.message),
        other => panic!("{body}: {other:?}"),
    }
}

/// The problem's code.
fn code(body: &str) -> &'static str {
    match conditions(body) {
        Conditions::Invalid(problem) => problem.code,
        other => panic!("{body}: {other:?}"),
    }
}

/// A pattern of `components`, compiled as the decoder compiles them.
fn pattern(base: Base, components: &[&str]) -> Pattern {
    compile(path(base, components), "test").unwrap_or_else(|p| panic!("{p:?}"))
}

fn role(name: &str) -> RoleName {
    RoleName(name.to_string())
}

fn path(base: Base, components: &[&str]) -> PathSpec {
    PathSpec {
        base,
        components: components.iter().map(ToString::to_string).collect(),
    }
}

#[test]
fn an_entry_without_conditions_has_none() {
    let text = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    message: \"M\"\n";
    let entries = parse_file("announcements.yml", text).unwrap();
    assert_eq!(entries[0].conditions, Conditions::None);
    let null = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    conditions:\n";
    assert_eq!(
        parse_file("a.yml", null).unwrap()[0].conditions,
        Conditions::None
    );
}

#[test]
fn every_kind_parses() {
    let list = valid(
        "      - folder: \"/srv/data\"\n      - file: \"{appdata}/sonarr/config.xml\"\n      \
         - folder_match: \"{appdata}/(delugevpn|qbittorrentvpn)\\\\d*\"\n      \
         - file_match: \"/srv/[a-z]+/x\\\\.conf\"\n      - role: sonarr\n      \
         - any:\n          - role: delugevpn\n          - role: qbittorrentvpn\n      \
         - all:\n          - folder: \"{role:sonarr}\"\n      - not:\n          \
         folder: \"{appdata}/rtorrent-rutorrent\"\n",
    );
    assert_eq!(
        list,
        vec![
            Condition::Folder(path(Base::Root, &["srv", "data"])),
            Condition::File(path(Base::Appdata, &["sonarr", "config.xml"])),
            Condition::FolderMatch(pattern(Base::Appdata, &["(delugevpn|qbittorrentvpn)\\d*"])),
            Condition::FileMatch(pattern(Base::Root, &["srv", "[a-z]+", "x\\.conf"])),
            Condition::Role(role("sonarr")),
            Condition::Any(vec![
                Condition::Role(role("delugevpn")),
                Condition::Role(role("qbittorrentvpn")),
            ]),
            Condition::All(vec![Condition::Folder(path(
                Base::Role(role("sonarr")),
                &[]
            ))]),
            Condition::Not(Box::new(Condition::Folder(path(
                Base::Appdata,
                &["rtorrent-rutorrent"]
            )))),
        ]
    );
}

#[test]
fn a_plain_path_reads_as_a_string() {
    assert_eq!(
        valid("      - folder: /srv/data\n"),
        vec![Condition::Folder(path(Base::Root, &["srv", "data"]))]
    );
}

#[test]
fn a_placeholder_alone_is_a_path() {
    assert_eq!(
        valid("      - folder: \"{appdata}\"\n"),
        vec![Condition::Folder(path(Base::Appdata, &[]))]
    );
}

#[test]
fn an_empty_list_is_valid() {
    assert_eq!(valid("      []\n"), Vec::<Condition>::new());
}

#[test]
fn the_structure_must_be_a_list_of_single_kind_mappings() {
    assert_eq!(
        invalid("      folder: \"/x\"\n"),
        "conditions: must be a list, not a mapping"
    );
    assert_eq!(
        invalid("      - \"/x\"\n"),
        "conditions[0]: must be a mapping with one kind, not a scalar"
    );
    assert_eq!(
        invalid("      - folder: \"/x\"\n        file: \"/y\"\n"),
        "conditions[0]: has 2 kinds (folder, file); a condition has exactly one"
    );
    assert_eq!(
        invalid("      - {}\n"),
        "conditions[0]: has no kind; a condition has exactly one"
    );
    assert_eq!(
        invalid("      - folders: \"/x\"\n"),
        "conditions[0]: unknown kind `folders`; the kinds are folder, file, folder_match, \
         file_match, role, variable, any, all and not"
    );
}

#[test]
fn a_value_must_be_a_string() {
    assert_eq!(
        invalid("      - folder: 123\n"),
        "conditions[0].folder: `123` must be a string"
    );
    assert_eq!(
        invalid("      - folder:\n          - \"/x\"\n"),
        "conditions[0].folder: must be a string, not a sequence"
    );
    assert_eq!(
        invalid("      - folder:\n"),
        "conditions[0].folder: is empty"
    );
    assert_eq!(
        invalid("      - role: true\n"),
        "conditions[0].role: `true` must be a string"
    );
}

/// A plain, untagged value is typed as Ansible's YAML 1.1 loader types
/// it (`PyYAML`'s implicit resolvers): one it reads as a bool, a number
/// or a timestamp isn't a string. Quoted and tagged values are read as
/// before (the maintainer, 2026-12-10). A plain `<<` or `=` fails the
/// file (`what_ansibles_constructor_refuses_fails_the_file`).
#[test]
fn a_plain_value_yaml_1_1_reads_as_another_type_is_not_a_string() {
    for word in [
        "yes",
        "No",
        "on",
        "OFF",
        "0755",
        "0x1f",
        "1_000",
        "1:30",
        "1.5",
        ".inf",
        "2027-01-10",
    ] {
        let body = format!("      - role: {word}\n");
        assert_eq!(
            invalid(&body),
            format!("conditions[0].role: `{word}` must be a string"),
            "{word}"
        );
        assert_eq!(code(&body), "ANN-C010", "{word}");
    }
    // Strings to YAML 1.1, though yaml.v3 reads them as numbers.
    for word in ["1e3", "0o17"] {
        assert_eq!(
            invalid(&format!("      - role: {word}\n")),
            format!(
                "conditions[0].role: `{word}` isn't a role name (a lower-case letter, then \
                 lower-case letters, digits and _)"
            )
        );
    }
    assert_eq!(
        valid("      - role: \"yes\"\n      - role: !!str off\n      - role: y\n"),
        [
            Condition::Role(role("yes")),
            Condition::Role(role("off")),
            Condition::Role(role("y")),
        ],
        "quoted, tagged, and a word YAML 1.1 reads as a string"
    );
}

/// What Ansible's constructor refuses in a condition fails the file, as
/// it fails Saltbox's load (the maintainer, 2026-12-10): a plain `<<` or
/// `=` value (F001), a tagged value that doesn't fit its tag (F004). At
/// run time the file warns and shows nothing, as any file that doesn't
/// load.
#[test]
fn what_ansibles_constructor_refuses_fails_the_file() {
    for (value, expected) in [
        ("<<", "ANN-F001"),
        ("=", "ANN-F001"),
        ("!!int abc", "ANN-F004"),
        ("!!bool maybe", "ANN-F004"),
        ("[a]", "ANN-C010"),
    ] {
        let text = format!(
            "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    \
             message: \"M\"\n    conditions:\n      - role: {value}\n"
        );
        let found = match crate::announcements::parse_checked("announcements.yml", &text) {
            Err(issues) => issues.iter().map(|coded| coded.code).collect::<Vec<_>>(),
            Ok(parsed) => match &parsed.entries[0].conditions {
                Conditions::Invalid(problem) => vec![problem.code],
                other => panic!("{value}: {other:?}"),
            },
        };
        assert_eq!(found, [expected], "{value}");
    }
}

/// At run time, such a value is an invalid condition like any other: the
/// entry is hidden, as decision D3 hides it.
#[test]
fn a_yaml_1_1_bool_as_a_role_hides_its_entry() {
    let text = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    \
                message: \"M\"\n    conditions:\n      - role: yes\n";
    let entries = parse_file("announcements.yml", text).unwrap_or_else(|i| panic!("{i:?}"));
    assert!(
        matches!(&entries[0].conditions, Conditions::Invalid(problem) if problem.code == "ANN-C010"),
        "{:?}",
        entries[0].conditions
    );
    assert!(!applies(crate::Checkout::Saltbox, &entries[0]));
}

/// Each problem carries the code Saltbox's contract gives its rule
/// (`schema/announcements.v1.md`), set where the problem is found.
#[test]
fn each_problem_carries_its_code() {
    let long_name = "a".repeat(256);
    let long_value = "/a".repeat(2049);
    let deep = format!("a{}", "*".repeat(201));
    for (body, expected) in [
        ("      folder: \"/x\"\n".to_string(), "ANN-C001"),
        ("      - any: \"/x\"\n".to_string(), "ANN-C001"),
        ("      - \"/x\"\n".to_string(), "ANN-C002"),
        ("      - {}\n".to_string(), "ANN-C003"),
        (
            "      - {folder: \"/x\", file: \"/y\"}\n".to_string(),
            "ANN-C003",
        ),
        ("      - nope: x\n".to_string(), "ANN-C004"),
        ("      - any: []\n".to_string(), "ANN-C005"),
        ("      - not:\n".to_string(), "ANN-C005"),
        ("      - folder: \"\"\n".to_string(), "ANN-C005"),
        (
            "      - not: {not: {not: {not: {folder: \"/x\"}}}}\n".to_string(),
            "ANN-C006",
        ),
        ("      - role: a\n".repeat(33), "ANN-C007"),
        ("      - folder: 123\n".to_string(), "ANN-C010"),
        ("      - folder: [\"/x\"]\n".to_string(), "ANN-C010"),
        ("      - folder: !!bool yes\n".to_string(), "ANN-C010"),
        ("      - folder: !!int 5\n".to_string(), "ANN-C010"),
        ("      - folder: \"opt/x\"\n".to_string(), "ANN-C020"),
        ("      - folder: \"/srv//x\"\n".to_string(), "ANN-C021"),
        ("      - folder: \"/srv/../x\"\n".to_string(), "ANN-C022"),
        ("      - folder: \"{home}/x\"\n".to_string(), "ANN-C023"),
        (
            "      - folder: \"/srv/{appdata}\"\n".to_string(),
            "ANN-C024",
        ),
        ("      - role: \"Sonarr\"\n".to_string(), "ANN-C025"),
        (
            "      - folder: \"{role:Sonarr}/x\"\n".to_string(),
            "ANN-C025",
        ),
        (format!("      - folder: \"{long_value}\"\n"), "ANN-C026"),
        (
            format!("      - folder: \"/srv/{long_name}\"\n"),
            "ANN-C027",
        ),
        (
            "      - folder_match: \"/srv/(a\"\n".to_string(),
            "ANN-C030",
        ),
        (
            "      - folder_match: \"/srv/.{0,50000}\"\n".to_string(),
            "ANN-C031",
        ),
        (
            format!("      - folder_match: \"/srv/{deep}\"\n"),
            "ANN-C032",
        ),
    ] {
        assert_eq!(code(&body), expected, "{body}");
    }
}

/// regex-syntax's nesting limit counts repetition operators and
/// bracketed classes as well as groups, together: 201 levels is past it.
/// Within a 255-byte component only repetitions reach it alone. (200 is
/// at it: Saltbox's conformance corpus has that case, which compiles
/// deeper than a debug test thread's stack holds.)
#[test]
fn the_regex_nesting_limit_counts_repetitions_and_classes() {
    let nested = |open: &str, close: &str, levels: usize, stars: usize| {
        format!(
            "      - folder_match: \"/srv/{}a{}{}\"\n",
            open.repeat(levels),
            close.repeat(levels),
            "*".repeat(stars)
        )
    };
    for (open, close) in [("", ""), ("(", ")"), ("[", "]")] {
        let levels = if open.is_empty() { 0 } else { 50 };
        assert_eq!(
            code(&nested(open, close, levels, 201 - levels)),
            "ANN-C032",
            "{open}"
        );
    }
}

#[test]
fn a_path_is_absolute_with_no_empty_dot_or_dot_dot_component() {
    assert_eq!(
        invalid("      - folder: \"opt/x\"\n"),
        "conditions[0].folder: `opt/x` isn't an absolute path or a placeholder"
    );
    assert_eq!(
        invalid("      - folder: \"/opt//x\"\n"),
        "conditions[0].folder: `/opt//x` has an empty component"
    );
    assert_eq!(
        invalid("      - file: \"/opt/x/\"\n"),
        "conditions[0].file: `/opt/x/` has an empty component"
    );
    assert_eq!(
        invalid("      - folder: \"/opt/./x\"\n"),
        "conditions[0].folder: `/opt/./x` has a `.` component"
    );
    assert_eq!(
        invalid("      - folder_match: \"{appdata}/../x\"\n"),
        "conditions[0].folder_match: `{appdata}/../x` has a `..` component"
    );
}

#[test]
fn a_placeholder_is_known_and_only_first() {
    assert_eq!(
        invalid("      - folder: \"{home}/x\"\n"),
        "conditions[0].folder: `{home}` isn't a placeholder; they are {appdata} and \
         {role:<name>}"
    );
    assert_eq!(
        invalid("      - folder: \"/srv/{appdata}\"\n"),
        "conditions[0].folder: `/srv/{appdata}` has a placeholder that isn't its whole first \
         component"
    );
    assert_eq!(
        invalid("      - file: \"{appdata}x/y\"\n"),
        "conditions[0].file: `{appdata}x/y` isn't an absolute path or a placeholder"
    );
}

#[test]
fn a_regex_repetition_is_not_a_placeholder() {
    assert_eq!(
        valid("      - folder_match: \"/srv/a{2,3}\"\n"),
        vec![Condition::FolderMatch(pattern(
            Base::Root,
            &["srv", "a{2,3}"]
        ))]
    );
}

#[test]
fn a_role_name_starts_with_a_letter_then_lower_case_letters_digits_and_underscores() {
    assert_eq!(
        invalid("      - role: \"Sonarr\"\n"),
        "conditions[0].role: `Sonarr` isn't a role name (a lower-case letter, then lower-case letters, digits and _)"
    );
    assert_eq!(
        invalid("      - folder: \"{role:sonarr-4k}/x\"\n"),
        "conditions[0].folder: `sonarr-4k` isn't a role name (a lower-case letter, then lower-case letters, digits and _)"
    );
    assert_eq!(
        invalid("      - folder: \"{role:}/x\"\n"),
        "conditions[0].folder: `` isn't a role name (a lower-case letter, then lower-case letters, digits and _)"
    );
    for name in ["1sonarr", "_sonarr"] {
        assert_eq!(
            invalid(&format!("      - role: \"{name}\"\n")),
            format!(
                "conditions[0].role: `{name}` isn't a role name (a lower-case letter, then lower-case letters, digits and _)"
            )
        );
    }
    assert_eq!(
        valid("      - role: \"s0n_arr\"\n"),
        [Condition::Role(role("s0n_arr"))]
    );
}

#[test]
fn any_and_all_are_not_empty_and_not_takes_one_condition() {
    assert_eq!(invalid("      - any: []\n"), "conditions[0].any: is empty");
    assert_eq!(
        invalid("      - all: \"/x\"\n"),
        "conditions[0].all: must be a list, not a scalar"
    );
    assert_eq!(
        invalid("      - not:\n          - folder: \"/x\"\n"),
        "conditions[0].not: must be a mapping with one kind, not a sequence"
    );
    assert_eq!(
        invalid("      - any:\n          - role: a\n          - nope: b\n"),
        "conditions[0].any[1]: unknown kind `nope`; the kinds are folder, file, folder_match, \
         file_match, role, variable, any, all and not"
    );
}

#[test]
fn nesting_stops_at_depth_four() {
    // Depth 1 is a condition in `conditions`; each any, all or not adds one.
    let four = "      - not:\n          any:\n            - all:\n                - role: a\n";
    assert_eq!(
        valid(four),
        vec![Condition::Not(Box::new(Condition::Any(vec![
            Condition::All(vec![Condition::Role(role("a"))])
        ])))]
    );
    let five = "      - not:\n          any:\n            - all:\n                - not:\n                    role: a\n";
    assert_eq!(
        invalid(five),
        "conditions[0].not.any[0].all[0].not: nested deeper than 4"
    );
}

#[test]
fn an_entry_has_at_most_32_conditions_counting_any_all_and_not() {
    let leaves = |n: usize| "      - role: a\n".repeat(n);
    assert_eq!(valid(&leaves(32)).len(), 32);
    assert_eq!(
        invalid(&leaves(33)),
        "conditions: has 33 conditions; at most 32"
    );
    // 31 leaves under one `any`: 32 in all.
    let any = format!("      - any:\n{}", "          - role: a\n".repeat(31));
    assert_eq!(valid(&any).len(), 1);
    let any = format!("      - any:\n{}", "          - role: a\n".repeat(32));
    assert_eq!(invalid(&any), "conditions: has 33 conditions; at most 32");
}

#[test]
fn a_malformed_condition_is_not_a_file_issue() {
    let text = "announcements:\n  - date: \"2027-01-10\"\n    title: \"bad\"\n    conditions:\n      \
                - nope: x\n  - date: \"2027-01-11\"\n    title: \"good\"\n";
    let entries = parse_file("announcements.yml", text).unwrap();
    assert!(matches!(entries[0].conditions, Conditions::Invalid(_)));
    assert_eq!(entries[1].conditions, Conditions::None);
}

#[test]
fn a_file_names_its_contract_version() {
    let entry = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    conditions:\n      \
                 - role: a\n";
    let one = parse_file("a.yml", &format!("schema: 1\n{entry}")).unwrap();
    assert!(matches!(one[0].conditions, Conditions::Valid(_)));
    let unsupported = parse_file("a.yml", &format!("schema: 2\n{entry}")).unwrap();
    assert_eq!(
        unsupported[0].conditions,
        Conditions::Unknown("the file's `schema: 2` isn't a version sb supports".to_string())
    );
    let quoted = parse_file("a.yml", &format!("schema: \"1\"\n{entry}")).unwrap();
    assert_eq!(
        quoted[0].conditions,
        Conditions::Unknown("the file's `schema:` '1' isn't a version number".to_string()),
        "a version is a number"
    );
    let without = "announcements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n";
    let unsupported = parse_file("a.yml", &format!("schema: 2\n{without}")).unwrap();
    assert_eq!(
        unsupported[0].conditions,
        Conditions::Unknown("the file's `schema: 2` isn't a version sb supports".to_string()),
        "even an entry without conditions"
    );
}

/// An entry whose legacy folder is missing (under a fresh temporary
/// directory), which hid it before sb stopped reading the legacy keys.
fn legacy_missing(dir: &tempfile::TempDir, conditions: Conditions) -> Announcement {
    Announcement {
        date: "2027-01-10".to_string(),
        title: "T".to_string(),
        required_folder: dir.path().join("missing").display().to_string(),
        conditions,
        ..Default::default()
    }
}

#[test]
fn an_invalid_condition_hides_its_entry() {
    let problem = Problem {
        path: "conditions[0]".to_string(),
        code: "ANN-C003",
        message: "has no kind; a condition has exactly one".to_string(),
    };
    let entry = Announcement {
        conditions: Conditions::Invalid(problem),
        ..Default::default()
    };
    assert!(!applies(crate::Checkout::Saltbox, &entry));
}

#[test]
fn an_unsupported_file_version_shows_its_entries() {
    let dir = tempfile::tempdir().expect("temp dir");
    let entry = legacy_missing(&dir, Conditions::Unknown("the file's version".to_string()));
    assert!(applies(crate::Checkout::Saltbox, &entry));
    assert!(
        applies(
            crate::Checkout::Saltbox,
            &legacy_missing(&dir, Conditions::None)
        ),
        "the legacy keys are read only by sb-go"
    );
}

#[test]
fn a_placeholder_inside_a_later_component_is_invalid() {
    assert_eq!(
        invalid("      - folder: \"/srv/{appdata}-old\"\n"),
        "conditions[0].folder: `/srv/{appdata}-old` has a placeholder that isn't its whole \
         first component"
    );
    assert_eq!(
        invalid("      - file: \"{appdata}/{role:sonarr}.bak\"\n"),
        "conditions[0].file: `{appdata}/{role:sonarr}.bak` has a placeholder that isn't its \
         whole first component"
    );
    assert_eq!(
        invalid("      - folder: \"/{appdata}\"\n"),
        "conditions[0].folder: `/{appdata}` has a placeholder that isn't its whole first \
         component"
    );
    assert_eq!(
        invalid("      - folder: \"/srv/{some_word}\"\n"),
        "conditions[0].folder: `/srv/{some_word}` has a placeholder that isn't its whole first \
         component",
        "a placeholder's word takes `_`"
    );
}

#[test]
fn braces_that_are_not_a_placeholder_are_text() {
    assert_eq!(
        valid("      - folder: \"/srv/{Appdata}/{}/a}b{c\"\n"),
        vec![Condition::Folder(path(
            Base::Root,
            &["srv", "{Appdata}", "{}", "a}b{c"]
        ))]
    );
}

#[test]
fn a_role_name_takes_digits_and_underscores() {
    assert_eq!(
        valid("      - role: sonarr4k\n      - folder: \"{role:plex_auth}/x\"\n"),
        vec![
            Condition::Role(role("sonarr4k")),
            Condition::Folder(path(Base::Role(role("plex_auth")), &["x"])),
        ]
    );
}

#[test]
fn an_empty_string_is_empty() {
    assert_eq!(
        invalid("      - folder: \"\"\n"),
        "conditions[0].folder: is empty"
    );
    assert_eq!(
        invalid("      - role: \"\"\n"),
        "conditions[0].role: is empty"
    );
}

/// The count comes first: an entry of more than 32 conditions is refused
/// for that, and none of its patterns is compiled, so a pattern that
/// wouldn't compile, first or past the 32nd, isn't what is reported.
#[test]
fn too_many_conditions_are_refused_before_any_pattern_compiles() {
    let good = |n: usize| "      - folder_match: /opt/a.*\n".repeat(n);
    let bad = "      - folder_match: \"/opt/(\"\n";
    assert_eq!(code(bad), "ANN-C030");
    for body in [format!("{bad}{}", good(32)), format!("{}{bad}", good(40))] {
        assert_eq!(code(&body), "ANN-C007", "{}", invalid(&body));
    }
    let nested = format!(
        "      - any:\n          - file_match: \"/opt/(\"\n{}",
        "          - not:\n              role: a\n".repeat(16)
    );
    assert_eq!(
        invalid(&nested),
        "conditions: has 34 conditions; at most 32"
    );
}

/// The count before decoding: an item that isn't a condition counts as
/// one, and nothing nested past depth 4 is counted, where decoding
/// refuses it as too deep.
#[test]
fn the_count_before_decoding_stops_at_the_depth_limit() {
    assert_eq!(code(&"      - x\n".repeat(33)), "ANN-C007");
    assert_eq!(code(&"      - x\n".repeat(32)), "ANN-C002");
    // A mapping with two kinds is one condition (decoding refuses it),
    // its `any`'s members not counted.
    let two_kinds =
        "      - any:\n".to_string() + &"          - role: a\n".repeat(40) + "        role: a\n";
    assert_eq!(code(&two_kinds), "ANN-C003");
    // Two `not`s, then an `any` at depth 3: its 40 members sit at depth 4
    // and are counted.
    let at_three = "      - not:\n          not:\n            any:\n".to_string()
        + &"              - role: a\n".repeat(40);
    assert_eq!(
        invalid(&at_three),
        "conditions: has 43 conditions; at most 32"
    );
    // Three `not`s, then an `any` at depth 4: its members sit at depth 5
    // (past MAX_DEPTH) and aren't counted, so decoding reports ANN-C006.
    let at_four = "      - not:\n          not:\n            not:\n              any:\n"
        .to_string()
        + &"                - role: a\n".repeat(40);
    assert_eq!(code(&at_four), "ANN-C006");
}

#[test]
fn not_counts_with_its_member() {
    let nots = |n: usize| "      - not:\n          role: a\n".repeat(n);
    assert_eq!(valid(&nots(16)).len(), 16);
    assert_eq!(
        invalid(&nots(17)),
        "conditions: has 34 conditions; at most 32"
    );
}

#[test]
fn an_unsupported_version_is_not_read_as_version_1() {
    let text = "schema: 2\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n    \
                conditions:\n      - newkind: x\n";
    let entries = parse_file("a.yml", text).unwrap();
    assert!(
        matches!(entries[0].conditions, Conditions::Unknown(_)),
        "{:?}",
        entries[0].conditions
    );
}

#[test]
fn a_schema_that_is_a_collection_is_not_a_version() {
    let text = "schema: [1]\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"T\"\n";
    assert_eq!(
        parse_file("a.yml", text).unwrap()[0].conditions,
        Conditions::Unknown("the file's `schema:` is a sequence, not a version number".to_string())
    );
}

use Verdict::{Fails, Holds, Unknown};

const VERDICTS: [Verdict; 3] = [Holds, Fails, Unknown];

/// A temporary directory holding `present/`, a folder, and `loop`, a
/// link to itself, which can't be checked.
fn scene() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join("present")).expect("dir");
    std::os::unix::fs::symlink(dir.path().join("loop"), dir.path().join("loop")).expect("link");
    dir
}

/// A folder condition in `dir` (from [`scene`]) that answers `verdict`:
/// `present` holds, `missing` fails, `loop` is unknown.
fn answering(dir: &tempfile::TempDir, verdict: Verdict) -> Condition {
    let name = match verdict {
        Holds => "present",
        Fails => "missing",
        Unknown => "loop",
    };
    Condition::Folder(rooted(&dir.path().join(name)))
}

fn verdict(condition: &Condition) -> Verdict {
    decide(std::slice::from_ref(condition)).verdict
}

#[test]
fn any_all_and_not_follow_kleene_logic() {
    let dir = scene();
    let kleene_or = |a: Verdict, b: Verdict| match (a, b) {
        (Holds, _) | (_, Holds) => Holds,
        (Fails, Fails) => Fails,
        _ => Unknown,
    };
    let kleene_not = |a: Verdict| match a {
        Holds => Fails,
        Fails => Holds,
        Unknown => Unknown,
    };
    for a in VERDICTS {
        assert_eq!(verdict(&answering(&dir, a)), a, "the leaf itself");
        assert_eq!(
            verdict(&Condition::Not(Box::new(answering(&dir, a)))),
            kleene_not(a),
            "not {a:?}"
        );
        for b in VERDICTS {
            let pair = || vec![answering(&dir, a), answering(&dir, b)];
            assert_eq!(
                verdict(&Condition::Any(pair())),
                kleene_or(a, b),
                "{a:?} or {b:?}"
            );
            assert_eq!(
                verdict(&Condition::All(pair())),
                kleene_not(kleene_or(kleene_not(a), kleene_not(b))),
                "{a:?} and {b:?}"
            );
            // The entry's list is an `all`.
            assert_eq!(
                decide(&pair()).verdict,
                verdict(&Condition::All(pair())),
                "list {a:?}, {b:?}"
            );
            for c in VERDICTS {
                let triple = || vec![answering(&dir, a), answering(&dir, b), answering(&dir, c)];
                let or = kleene_or(kleene_or(a, b), c);
                let and = kleene_not(kleene_or(
                    kleene_or(kleene_not(a), kleene_not(b)),
                    kleene_not(c),
                ));
                assert_eq!(
                    verdict(&Condition::Any(triple())),
                    or,
                    "any {a:?} {b:?} {c:?}"
                );
                assert_eq!(
                    verdict(&Condition::All(triple())),
                    and,
                    "all {a:?} {b:?} {c:?}"
                );
                assert_eq!(decide(&triple()).verdict, and, "list {a:?} {b:?} {c:?}");
            }
        }
    }
}

/// Which leaf a list reports: the first that answers the list's result,
/// for `any` and `all` alike.
#[test]
fn the_reported_leaf_is_the_first_with_the_result() {
    let dir = scene();
    let leaf = |list: &Condition| {
        let decision = decide(std::slice::from_ref(list));
        let deciding = decision.deciding.expect("a leaf");
        (
            decision.verdict,
            deciding.condition.clone(),
            deciding.verdict,
        )
    };
    let present = answering(&dir, Holds);
    let missing = answering(&dir, Fails);
    let looping = answering(&dir, Unknown);
    let missing_too = Condition::Folder(rooted(&dir.path().join("missing-too")));
    let looping_too = Condition::Folder(rooted(&dir.path().join("loop/x")));
    let present_too = Condition::Folder(rooted(dir.path()));
    for (list, want) in [
        (
            Condition::All(vec![present.clone(), present_too.clone()]),
            (Holds, present.clone()),
        ),
        (
            Condition::Any(vec![missing.clone(), missing_too.clone()]),
            (Fails, missing.clone()),
        ),
        (
            Condition::Any(vec![looping.clone(), looping_too.clone()]),
            (Unknown, looping.clone()),
        ),
        (
            Condition::All(vec![looping.clone(), present.clone(), missing.clone()]),
            (Fails, missing.clone()),
        ),
        (
            Condition::Any(vec![looping.clone(), missing.clone(), present.clone()]),
            (Holds, present.clone()),
        ),
        (
            Condition::All(vec![present.clone(), looping.clone()]),
            (Unknown, looping.clone()),
        ),
    ] {
        let (verdict, condition, own) = leaf(&list);
        assert_eq!((verdict, &condition), (want.0, &want.1), "{list:?}");
        assert_eq!(own, verdict, "no not: the leaf's own answer is the result");
    }
}

#[test]
fn an_empty_list_holds() {
    let decision = decide(&[]);
    assert_eq!(decision.verdict, Holds);
    assert!(decision.deciding.is_none());
}

/// `name`, absolute, as a root path spec.
fn rooted(path: &std::path::Path) -> PathSpec {
    PathSpec {
        base: Base::Root,
        components: path
            .components()
            .skip(1)
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect(),
    }
}

#[test]
fn folder_and_file_check_the_kind_links_followed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path().join("folder");
    let file = dir.path().join("file");
    std::fs::create_dir(&folder).expect("dir");
    std::fs::write(&file, "x").expect("file");
    std::os::unix::fs::symlink(&folder, dir.path().join("to-folder")).expect("link");
    std::os::unix::fs::symlink(&file, dir.path().join("to-file")).expect("link");
    std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join("dangling")).expect("link");
    let folder_is = |name: &str| verdict(&Condition::Folder(rooted(&dir.path().join(name))));
    let file_is = |name: &str| verdict(&Condition::File(rooted(&dir.path().join(name))));
    assert_eq!(folder_is("folder"), Holds);
    assert_eq!(folder_is("to-folder"), Holds, "a link to a folder");
    assert_eq!(folder_is("file"), Fails, "the wrong kind");
    assert_eq!(folder_is("missing"), Fails);
    assert_eq!(folder_is("dangling"), Fails, "a link to nothing is missing");
    assert_eq!(file_is("file"), Holds);
    assert_eq!(file_is("to-file"), Holds, "a link to a file");
    assert_eq!(file_is("folder"), Fails, "the wrong kind");
    assert_eq!(file_is("missing"), Fails);
    assert_eq!(
        folder_is("file/below"),
        Unknown,
        "under a file can't be checked, as sb-go's gate says"
    );
}

#[test]
fn a_path_that_cannot_be_checked_is_unknown() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("file"), "x").expect("file");
    assert_eq!(
        verdict(&Condition::File(rooted(&dir.path().join("file/below")))),
        Unknown,
        "under a file"
    );
    std::os::unix::fs::symlink(dir.path().join("b"), dir.path().join("a")).expect("link");
    std::os::unix::fs::symlink(dir.path().join("a"), dir.path().join("b")).expect("link");
    assert_eq!(
        verdict(&Condition::Folder(rooted(&dir.path().join("a")))),
        Unknown,
        "a link loop"
    );
    let long = "n".repeat(300);
    assert_eq!(
        verdict(&Condition::File(rooted(&dir.path().join(long)))),
        Unknown,
        "a name too long"
    );
}

#[test]
fn roles_are_not_resolved_yet() {
    for condition in [
        Condition::File(path(Base::Role(role("sonarr")), &["config.xml"])),
        Condition::Role(role("sonarr")),
    ] {
        assert_eq!(verdict(&condition), Unknown, "{condition:?}");
    }
}

#[test]
fn the_deciding_condition_is_the_leaf_that_gave_the_result() {
    let dir = scene();
    let holds = answering(&dir, Holds);
    let fails = answering(&dir, Fails);
    let unknown = answering(&dir, Unknown);
    let list = [
        holds.clone(),
        Condition::Any(vec![fails.clone(), unknown.clone()]),
        fails.clone(),
    ];
    let decision = decide(&list);
    assert_eq!(decision.verdict, Fails);
    assert_eq!(
        decision.deciding.expect("a leaf").condition,
        &fails,
        "the first failing"
    );
    let list = [
        holds.clone(),
        Condition::Any(vec![fails.clone(), unknown.clone()]),
    ];
    let decision = decide(&list);
    assert_eq!(decision.verdict, Unknown);
    assert_eq!(decision.deciding.expect("a leaf").condition, &unknown);
    let list = [Condition::Not(Box::new(fails.clone()))];
    let decision = decide(&list);
    assert_eq!(decision.verdict, Holds);
    let deciding = decision.deciding.expect("a leaf");
    assert_eq!(deciding.condition, &fails, "not's member");
    assert_eq!(deciding.verdict, Fails, "its own answer, before the not");
    assert_eq!(
        deciding.path.as_deref(),
        Some(dir.path().join("missing").as_path())
    );
}

#[test]
fn a_condition_reads_as_written() {
    assert_eq!(
        path(Base::Appdata, &["sonarr", "config.xml"]).to_string(),
        "{appdata}/sonarr/config.xml"
    );
    assert_eq!(
        path(Base::Role(role("plex")), &[]).to_string(),
        "{role:plex}"
    );
    assert_eq!(path(Base::Root, &["srv", "a{2}"]).to_string(), "/srv/a{2}");
    assert_eq!(path(Base::Root, &[]).to_string(), "/");
    assert_eq!(Condition::Role(role("plex")).kind(), "role");
    assert_eq!(
        Condition::FileMatch(pattern(Base::Root, &["x"])).kind(),
        "file_match"
    );
}

#[test]
fn conditions_decide_an_entry_over_the_legacy_keys() {
    let dir = scene();
    let repo = crate::Checkout::Saltbox;
    // The legacy folder is missing; the conditions hold: shown.
    let entry = legacy_missing(&dir, Conditions::Valid(vec![answering(&dir, Holds)]));
    assert!(applies(repo, &entry));
    let entry = legacy_missing(&dir, Conditions::Valid(vec![answering(&dir, Unknown)]));
    assert!(applies(repo, &entry), "unknown is shown");
    let entry = Announcement {
        conditions: Conditions::Valid(vec![answering(&dir, Fails)]),
        ..Default::default()
    };
    assert!(!applies(repo, &entry), "failing conditions hide it");
}

#[test]
fn a_pattern_compiles_each_component_that_has_metacharacters() {
    let Condition::FolderMatch(found) =
        &valid("      - folder_match: \"/srv/data/(a|b)\\\\d+\"\n")[0]
    else {
        panic!("a folder_match");
    };
    assert_eq!(found.to_string(), "/srv/data/(a|b)\\d+");
    let kinds = found.regex.clone();
    assert_eq!(
        kinds,
        [false, false, true],
        "srv and data are joined as they are"
    );
}

#[test]
fn a_component_that_reads_as_its_own_text_is_joined() {
    let Condition::FolderMatch(found) =
        &valid("      - folder_match: \"/srv/sonarr-4k/a#b&c~d/x+\"\n")[0]
    else {
        panic!("a folder_match");
    };
    let kinds = found.regex.clone();
    assert_eq!(
        kinds,
        [false, false, false, true],
        "-, #, & and ~ mean nothing outside a class"
    );
    let Condition::FolderMatch(escaped) = &valid("      - folder_match: \"/srv/\\\\.\\\\.\"\n")[0]
    else {
        panic!("a folder_match");
    };
    assert_eq!(
        escaped.regex,
        [false, true],
        "an escape is matched, never joined as the text it stands for"
    );
}

#[test]
fn a_deeply_nested_component_fails_on_one_line() {
    for depth in 190..=260 {
        let component = format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
        let result = compile(path(Base::Root, &["srv", &component]), "test");
        if let Err(problem) = result {
            assert!(
                !problem.message.contains('\n'),
                "{depth}: {}",
                problem.message
            );
        }
    }
    assert!(
        compile(
            path(
                Base::Root,
                &[&format!("{}a{}", "(".repeat(250), ")".repeat(250))]
            ),
            "test"
        )
        .is_err()
    );
}

#[test]
fn a_component_is_anchored_at_both_ends() {
    assert_eq!(
        invalid("      - folder_match: \"/srv/a)|(?:.*\"\n"),
        "conditions[0].folder_match: `/srv/a)|(?:.*` component `a)|(?:.*` doesn't compile: \
         unopened group"
    );
    let dir = tempfile::tempdir().expect("temp dir");
    folder(dir.path(), "qbittorrentvpn2");
    folder(dir.path(), "ab");
    let verdict_of =
        |tail: &str| decide(&[Condition::FolderMatch(under(dir.path(), &[tail]))]).verdict;
    assert_eq!(verdict_of("bit.*"), Fails, "anchored at the start");
    assert_eq!(verdict_of("qbit"), Fails, "anchored at the end");
    assert_eq!(verdict_of("a|bc"), Fails, "the alternation is grouped");
    assert_eq!(verdict_of("ab|c"), Holds);
}

#[test]
fn patterns_are_equal_when_written_alike() {
    let written = |text: &str| compile(path(Base::Root, &["srv", text]), "test").expect("compiles");
    assert_eq!(written("a+"), written("a+"));
    assert_ne!(written("a+"), written("b+"));
}

#[test]
fn a_verbose_component_compiles_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    folder(dir.path(), "a");
    let pattern = under(dir.path(), &["(?x)a#c"]);
    assert_eq!(pattern.regex.last(), Some(&true));
    assert_eq!(decide(&[Condition::FolderMatch(pattern)]).verdict, Holds);
}

#[test]
fn paths_and_patterns_longer_than_linux_allows_are_invalid() {
    let name = "a".repeat(256);
    assert_eq!(
        invalid(&format!("      - folder: \"/srv/{name}\"\n")),
        format!("conditions[0].folder: `/srv/{name}` has a component longer than 255 bytes")
    );
    assert!(matches!(
        &valid(&format!(
            "      - file_match: \"/srv/{}\"\n",
            "a".repeat(255)
        ))[0],
        Condition::FileMatch(_)
    ));
    let long = "/a".repeat(2049);
    assert_eq!(
        invalid(&format!("      - folder_match: \"{long}\"\n")),
        "conditions[0].folder_match: the value is longer than 4096 bytes"
    );
    assert!(matches!(
        &valid(&format!(
            "      - folder_match: \"{}\"\n",
            "/a".repeat(2048)
        ))[0],
        Condition::FolderMatch(_)
    ));
}

#[test]
fn a_regex_compiles_within_its_size_limit() {
    assert_eq!(
        invalid("      - folder_match: \"/srv/.{0,50000}\"\n"),
        "conditions[0].folder_match: `/srv/.{0,50000}` component `.{0,50000}` doesn't compile: \
         it compiles to more than the 65536-byte limit"
    );
    assert!(matches!(
        &valid("      - folder_match: \"/srv/[a-z0-9._-]{1,255}\"\n")[0],
        Condition::FolderMatch(_)
    ));
}

#[test]
fn a_long_run_of_literal_components_is_joined_without_recursing() {
    let tail: Vec<String> = std::iter::repeat_n("a".to_string(), 2000)
        .chain(["x.".to_string()])
        .collect();
    let tail: Vec<&str> = tail.iter().map(String::as_str).collect();
    let pattern = compile(path(Base::Root, &tail), "test").expect("compiles");
    let verdict = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || decide(&[Condition::FolderMatch(pattern)]).verdict)
        .expect("thread")
        .join()
        .expect("no overflow");
    assert_eq!(verdict, Fails);
}

#[test]
fn a_pattern_that_does_not_compile_is_invalid() {
    assert_eq!(
        invalid("      - folder_match: \"/srv/(a\"\n"),
        "conditions[0].folder_match: `/srv/(a` component `(a` doesn't compile: unclosed group"
    );
    assert_eq!(
        invalid("      - file_match: \"{appdata}/x/a{2,1}\"\n"),
        "conditions[0].file_match: `{appdata}/x/a{2,1}` component `a{2,1}` doesn't compile: \
         invalid repetition count range, the start must be <= the end"
    );
}

/// `name` under `dir`, made a folder.
fn folder(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).expect("folder");
    path
}

/// `name` under `dir`, made a file.
fn file(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "x").expect("file");
    path
}

/// A pattern rooted at `dir`, whose own components are joined as they
/// are whatever characters the temporary directory's path has, with
/// `tail` compiled after it.
fn under(dir: &Path, tail: &[&str]) -> Pattern {
    let head = rooted(dir);
    let compiled = compile(path(Base::Root, tail), "test").expect("compiles");
    let mut regex = vec![false; head.components.len()];
    regex.extend(compiled.regex);
    let mut spec = head;
    spec.components.extend(compiled.spec.components);
    Pattern { spec, regex }
}

fn matched(condition: &Condition) -> (Verdict, Option<std::path::PathBuf>) {
    let decision = decide(std::slice::from_ref(condition));
    (decision.verdict, decision.deciding.and_then(|d| d.path))
}

#[test]
fn a_pattern_holds_at_the_first_match_of_its_kind() {
    let dir = tempfile::tempdir().expect("temp dir");
    let qbit = folder(dir.path(), "qbittorrentvpn2");
    file(dir.path(), "delugevpn");
    let config = file(&qbit, "qBittorrent.conf");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["(delugevpn|qbittorrentvpn)\\d*"]
        ))),
        (Holds, Some(qbit.clone())),
        "delugevpn is a file, so the folder is qbittorrentvpn2"
    );
    assert_eq!(
        matched(&Condition::FileMatch(under(
            dir.path(),
            &["qbit.*", "qBittorrent\\.conf"]
        ))),
        (Holds, Some(config))
    );
    assert_eq!(
        matched(&Condition::FileMatch(under(dir.path(), &["qbit.*"]))).0,
        Fails,
        "the wrong kind"
    );
    assert_eq!(
        matched(&Condition::FolderMatch(under(dir.path(), &["qbit"]))).0,
        Fails,
        "anchored: a prefix doesn't match"
    );
    assert_eq!(
        matched(&Condition::FolderMatch(under(dir.path(), &["QBIT.*"]))).0,
        Fails,
        "case-sensitive"
    );
}

#[test]
fn literal_components_are_joined_and_regex_components_read_their_parent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let target = folder(dir.path(), "a/b1/c/d");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["a", "b\\d", "c", "d"]
        ))),
        (Holds, Some(target))
    );
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["missing", "b\\d"]
        )))
        .0,
        Fails,
        "a parent that doesn't exist"
    );
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["a", "b\\d", "missing"]
        )))
        .0,
        Fails
    );
    file(dir.path(), "a/plain");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["a", "plai.", "x"]
        )))
        .0,
        Fails,
        "a file where a parent should be fails that branch"
    );
}

#[test]
fn a_link_is_followed() {
    let dir = tempfile::tempdir().expect("temp dir");
    folder(dir.path(), "real/inner");
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link1")).expect("link");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["link\\d", "inn.r"]
        ))),
        (Holds, Some(dir.path().join("link1/inner")))
    );
}

#[test]
fn a_name_that_is_not_utf8_matches_as_bytes() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let name = std::ffi::OsStr::from_bytes(b"keep\xff");
    std::fs::create_dir(dir.path().join(name)).expect("folder");
    assert_eq!(
        matched(&Condition::FolderMatch(under(dir.path(), &["keep."]))),
        (Holds, Some(dir.path().join(name)))
    );
    assert_eq!(
        matched(&Condition::FolderMatch(under(dir.path(), &["kee\\w\\xFF"]))).0,
        Holds,
        "a byte escape"
    );
}

#[test]
fn an_unreadable_directory_is_unknown_unless_another_branch_matches() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::os::unix::fs::symlink(dir.path().join("loop1"), dir.path().join("loop1")).expect("link");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["loop\\d", "x."]
        )))
        .0,
        Unknown,
        "the loop can't be read"
    );
    folder(dir.path(), "loop2/xy");
    assert_eq!(
        matched(&Condition::FolderMatch(under(
            dir.path(),
            &["loop\\d", "x."]
        )))
        .0,
        Holds,
        "another branch matches"
    );
}

#[test]
fn the_walk_stops_at_its_cap_and_answers_unknown() {
    assert_eq!(MAX_ENTRIES, 10_000);
    let dir = tempfile::tempdir().expect("temp dir");
    for n in 0..6 {
        file(dir.path(), &format!("f{n}"));
    }
    let wanted = Condition::FolderMatch(under(dir.path(), &["f\\d"]));
    let cap = |entries| {
        let decision = super::decide_capped(
            std::slice::from_ref(&wanted),
            &context(),
            crate::Checkout::Saltbox,
            entries,
        );
        decision.verdict
    };
    assert_eq!(cap(6), Fails, "all six read, no folder");
    assert_eq!(cap(5), Unknown, "the cap reached with no match");
    folder(dir.path(), "f9");
    assert_eq!(cap(7), Holds);
}

#[test]
fn the_cap_counts_every_directory_a_pattern_reads() {
    let dir = tempfile::tempdir().expect("temp dir");
    for parent in ["a", "b"] {
        folder(dir.path(), parent);
        for n in 0..3 {
            file(dir.path(), &format!("{parent}/f{n}"));
        }
    }
    let wanted = Condition::FolderMatch(under(dir.path(), &[".", "f\\d"]));
    let cap = |entries| {
        super::decide_capped(
            std::slice::from_ref(&wanted),
            &context(),
            crate::Checkout::Saltbox,
            entries,
        )
        .verdict
    };
    assert_eq!(cap(8), Fails, "two in the root, three in each folder");
    assert_eq!(cap(7), Unknown);
}

#[test]
fn a_run_shares_one_budget_across_its_patterns() {
    let dir = tempfile::tempdir().expect("temp dir");
    for n in 0..6 {
        file(dir.path(), &format!("f{n}"));
    }
    let context = context();
    context.entries.set(8);
    let none = Condition::FileMatch(under(dir.path(), &[".*\\.none"]));
    // `any`, so the second is decided after the first fails.
    let list = [Condition::Any(vec![none.clone(), none])];
    let decision = super::decide(&list, &context, crate::Checkout::Saltbox);
    assert_eq!(decision.verdict, Unknown, "the second reads only two");
    assert_eq!(context.remaining(), 0);
    let context = super::Context::new(&Checkouts::new(
        Path::new("/nonexistent-invented-root"),
        None,
    ));
    context.entries.set(20);
    let one = [Condition::FileMatch(under(dir.path(), &[".*\\.none"]))];
    assert_eq!(
        super::decide(&one, &context, crate::Checkout::Saltbox).verdict,
        Fails
    );
    assert_eq!(context.remaining(), 14, "one walk spends what it read");
    assert_eq!(super::MAX_RUN_ENTRIES, 100_000);
}

#[test]
fn a_match_that_cannot_be_checked_is_unknown() {
    let dir = scene();
    let wanted = Condition::FolderMatch(under(dir.path(), &["loo."]));
    assert_eq!(decide(std::slice::from_ref(&wanted)).verdict, Unknown);
}

/// `all.yml`'s two lines as Saltbox has them (sb-config's guard; the
/// same text as `crate::testing::SALTBOX_ALL_YML`, without its `---`).
const ALL_YML: &str = "server_root_path: \"/\"\n\
     server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n";

/// A context whose Saltbox root has Saltbox's `all.yml` and an inventory
/// holding `text` (none when `None`).
fn inventory(text: Option<&str>) -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().expect("temp dir");
    let all = dir.path().join("inventories/group_vars/all.yml");
    std::fs::create_dir_all(all.parent().expect("parent")).expect("dirs");
    std::fs::write(all, ALL_YML).expect("all.yml");
    if let Some(text) = text {
        let file = dir.path().join("inventories/host_vars/localhost.yml");
        std::fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
        std::fs::write(file, text).expect("inventory");
    }
    let context = Context::new(&Checkouts::new(dir.path(), None));
    (dir, context)
}

#[test]
fn an_inventory_that_cannot_be_read_leaves_appdata_unknown() {
    let (dir, context) = inventory(None);
    let file = dir.path().join("inventories/host_vars/localhost.yml");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    std::fs::write(&file, b"server_appdata_path: /srv/\xFF\n").expect("inventory");
    assert_eq!(context.appdata(), None);
}

fn appdata(text: Option<&str>) -> Option<std::path::PathBuf> {
    let (_dir, context) = inventory(text);
    context.appdata().map(Path::to_path_buf)
}

#[test]
fn appdata_is_read_strictly() {
    let opt = Some(std::path::PathBuf::from("/opt"));
    assert_eq!(
        appdata(Some("server_appdata_path: \"srv/data\"\n")),
        None,
        "relative"
    );
    assert_eq!(appdata(None), opt, "no inventory");
    assert_eq!(appdata(Some("other: 1\n")), opt, "not set");
    assert_eq!(
        appdata(Some(
            "server_appdata_path: \"{{ base }}/data\"\nbase: /srv\n"
        )),
        Some("/srv/data".into()),
        "a user's value, as the resolver evaluates it"
    );
    assert_eq!(
        appdata(Some("server_appdata_path: /srv/data\n")),
        Some("/srv/data".into())
    );
    assert_eq!(
        appdata(Some("server_appdata_path: \"/srv/data/\"\n")),
        Some("/srv/data".into())
    );
    assert_eq!(
        appdata(Some("server_appdata_path: \'/srv//data\'\n")),
        Some("/srv/data".into())
    );
    assert_eq!(
        appdata(Some("server_appdata_path: !unsafe /srv/data\n")),
        Some("/srv/data".into())
    );
    for text in [
        "server_appdata_path:\n",
        "server_appdata_path: ~\n",
        "server_appdata_path: 1_000\n",
        "server_appdata_path: yes\n",
        "server_appdata_path: srv/data\n",
        "server_appdata_path: \"{{ server_root_path }}/opt\"\n",
        "server_appdata_path: \"{{ base }}\"\nbase: rel\n",
        "<<: {server_appdata_path: /x}\n",
        "server_appdata_path: [/srv]\n",
        "server_appdata_path: !custom /srv\n",
        "server_appdata_path: /a\nserver_appdata_path: /b\n",
        "server_appdata_path: \"/a\n",
    ] {
        assert_eq!(appdata(Some(text)), None, "{text}");
    }
}

#[test]
fn appdata_is_read_once_per_context() {
    let (dir, context) = inventory(Some("server_appdata_path: /srv/one\n"));
    assert_eq!(context.appdata(), Some(Path::new("/srv/one")));
    std::fs::write(
        dir.path().join("inventories/host_vars/localhost.yml"),
        "server_appdata_path: /srv/two\n",
    )
    .expect("rewrite");
    assert_eq!(context.appdata(), Some(Path::new("/srv/one")));
}

#[test]
fn appdata_paths_and_patterns_start_at_the_inventorys_value() {
    let data = tempfile::tempdir().expect("data");
    let sonarr = folder(data.path(), "sonarr");
    let config = file(&sonarr, "config.xml");
    let (_dir, context) = inventory(Some(&format!(
        "server_appdata_path: {}\n",
        data.path().display()
    )));
    let decided = |condition: Condition| {
        let decision = super::decide(
            std::slice::from_ref(&condition),
            &context,
            crate::Checkout::Saltbox,
        );
        (decision.verdict, decision.deciding.and_then(|d| d.path))
    };
    assert_eq!(
        decided(Condition::File(path(
            Base::Appdata,
            &["sonarr", "config.xml"]
        ))),
        (Holds, Some(config))
    );
    assert_eq!(
        decided(Condition::FolderMatch(pattern(Base::Appdata, &["son.rr"]))),
        (Holds, Some(sonarr))
    );
    assert_eq!(
        decided(Condition::Folder(path(Base::Appdata, &[]))).0,
        Holds,
        "{{appdata}} alone"
    );
    let (_dir, unknown) = inventory(Some("server_appdata_path: yes\n"));
    let sonarr = [Condition::Folder(path(Base::Appdata, &["sonarr"]))];
    let decision = super::decide(&sonarr, &unknown, crate::Checkout::Saltbox);
    assert_eq!(
        decision.verdict, Unknown,
        "an inventory sb can't read exactly"
    );
}

#[test]
fn appdata_is_unknown_without_saltboxs_all_yml() {
    let (dir, context) = inventory(Some("server_appdata_path: /srv/data\n"));
    std::fs::remove_file(dir.path().join("inventories/group_vars/all.yml")).expect("remove");
    assert_eq!(context.appdata(), None, "the resolver's guard");
}

/// An invented server: a Saltbox root with Saltbox's `all.yml`, a
/// `localhost.yml` setting `server_appdata_path` to `appdata` before
/// `inventory`, and roles' metadata at the paths given (relative to the
/// root, or to the Sandbox checkout under `appdata` when they start with
/// `sandbox/`).
struct Server {
    root: tempfile::TempDir,
    appdata: tempfile::TempDir,
}

impl Server {
    fn new(inventory: &str, metadata: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().expect("root");
        let appdata = tempfile::tempdir().expect("appdata");
        let put = |path: std::path::PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, text).expect("write");
        };
        put(root.path().join("inventories/group_vars/all.yml"), ALL_YML);
        put(
            root.path().join("inventories/host_vars/localhost.yml"),
            &format!(
                "server_appdata_path: \"{}\"\n{inventory}",
                appdata.path().display()
            ),
        );
        for (relative, text) in metadata {
            let path = match relative.strip_prefix("sandbox/") {
                Some(rest) => appdata.path().join("sandbox").join(rest),
                None => root.path().join(relative),
            };
            put(path, text);
        }
        Self { root, appdata }
    }

    /// A folder under its appdata path, made.
    fn folder(&self, name: &str) -> std::path::PathBuf {
        folder(self.appdata.path(), name)
    }

    /// `condition`'s verdict for an entry of `repo`'s file, and the path
    /// that gave it, in a run of its own.
    fn decided(&self, repo: crate::Checkout, condition: &Condition) -> (Verdict, Option<PathBuf>) {
        let context = Context::new(&Checkouts::new(self.root.path(), None));
        let decision = super::decide(std::slice::from_ref(condition), &context, repo);
        (decision.verdict, decision.deciding.and_then(|d| d.path))
    }
}

/// Schema 1 metadata of a multi role whose instances default to `role`,
/// its folder its name under `{appdata}`.
fn multi_role(role: &str) -> String {
    format!(
        "schema: 1\ninstances:\n  multi: [\"{role}\"]\npaths:\n  folder: \"{{name}}\"\n  \
         location: \"{{appdata}}/{{folder}}\"\n"
    )
}

const SALTBOX: crate::Checkout = crate::Checkout::Saltbox;
const SANDBOX: crate::Checkout = crate::Checkout::Sandbox;

#[test]
fn a_role_holds_when_any_instance_folder_exists() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    let sonarr = Condition::Role(role("sonarr"));
    assert_eq!(
        server.decided(SALTBOX, &sonarr).0,
        Fails,
        "no instance's folder"
    );
    let four_k = server.folder("sonarr-4k");
    assert_eq!(server.decided(SALTBOX, &sonarr), (Holds, Some(four_k)));
    let empty = Server::new(
        "sonarr_instances: []\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    assert_eq!(
        empty.decided(SALTBOX, &sonarr),
        (Fails, None),
        "no instances"
    );
}

#[test]
fn a_role_sb_cant_resolve_is_unknown_unless_an_instance_holds() {
    let sonarr = Condition::Role(role("sonarr"));
    let unmigrated = Server::new("", &[]);
    assert_eq!(
        unmigrated.decided(SALTBOX, &sonarr),
        (Unknown, None),
        "no metadata"
    );
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_location: \"{{ x | y }}\"\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    assert_eq!(
        server.decided(SALTBOX, &sonarr),
        (Unknown, None),
        "one instance unknown, the other missing"
    );
    let plain = server.folder("sonarr");
    assert_eq!(server.decided(SALTBOX, &sonarr), (Holds, Some(plain)));
}

#[test]
fn role_placeholders_expand_to_each_instance() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_location: \"{{ elsewhere }}\"\n\
         elsewhere: /nonexistent-invented-root/4k\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    let config = Condition::File(path(Base::Role(role("sonarr")), &["config.xml"]));
    let matched = Condition::FileMatch(pattern(Base::Role(role("sonarr")), &["con.*\\.xml"]));
    assert_eq!(
        server.decided(SALTBOX, &config),
        (Fails, Some(server.appdata.path().join("sonarr/config.xml"))),
        "the first instance's path when all fail"
    );
    assert_eq!(server.decided(SALTBOX, &matched).0, Fails);
    let sonarr = server.folder("sonarr");
    let xml = file(&sonarr, "config.xml");
    assert_eq!(server.decided(SALTBOX, &config), (Holds, Some(xml.clone())));
    assert_eq!(server.decided(SALTBOX, &matched), (Holds, Some(xml)));
}

#[test]
fn each_file_sees_its_own_checkouts_roles() {
    let server = Server::new(
        "",
        &[(
            "sandbox/roles/example/meta/saltbox_role.yml",
            &multi_role("example"),
        )],
    );
    let example = Condition::Role(role("example"));
    let folder = server.folder("example");
    assert_eq!(server.decided(SANDBOX, &example), (Holds, Some(folder)));
    assert_eq!(
        server.decided(SALTBOX, &example),
        (Unknown, None),
        "Saltbox's entries don't see Sandbox's roles"
    );
}

#[test]
fn a_removed_role_resolves_through_its_retired_metadata() {
    let retired = "schema: 1\ninstances:\n  single: \"delugevpn\"\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\nretired: \"2027-01-10\"\n";
    let server = Server::new("", &[("roles_retired/delugevpn.yml", retired)]);
    let removed = Condition::Any(vec![
        Condition::Role(role("delugevpn")),
        Condition::Role(role("qbittorrentvpn")),
    ]);
    assert_eq!(
        server.decided(SALTBOX, &removed).0,
        Unknown,
        "qbittorrentvpn has no metadata"
    );
    let folder = server.folder("delugevpn");
    assert_eq!(server.decided(SALTBOX, &removed), (Holds, Some(folder)));
}

/// Kleene's `any` over instances: the first that holds decides, wherever
/// it is; else an unknown start or check is unknown, with the first
/// unknown one's path; else fails, with the first failing one's; and no
/// instance fails.
#[test]
fn any_start_is_kleenes_any_over_instances() {
    let p = |name: &str| Some(PathBuf::from(name));
    // Each start's answer is named by its path.
    let check = |start: &Path| {
        let verdict = match start.to_str() {
            Some(name) if name.starts_with("/holds") => Holds,
            Some(name) if name.starts_with("/unknown") => Unknown,
            _ => Fails,
        };
        (verdict, Some(start.to_path_buf()))
    };
    let any = |starts: &[Option<PathBuf>]| any_start(starts, check);
    assert_eq!(any(&[None, p("/holds")]), (Holds, p("/holds")));
    assert_eq!(any(&[p("/unknown"), p("/holds")]), (Holds, p("/holds")));
    assert_eq!(
        any(&[p("/fails1"), p("/unknown1"), p("/unknown2")]),
        (Unknown, p("/unknown1"))
    );
    assert_eq!(any(&[p("/fails1"), None, p("/unknown")]), (Unknown, None));
    assert_eq!(any(&[p("/fails1"), p("/fails2")]), (Fails, p("/fails1")));
    assert_eq!(any(&[]), (Fails, None));
}

/// A role's instances unknown before the one that holds: it holds.
#[test]
fn an_unknown_instance_before_a_holding_one_holds() {
    let server = Server::new(
        "sonarr_instances: [sonarr-4k, sonarr]\nsonarr-4k_paths_location: \"{{ x | y }}\"\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    let plain = server.folder("sonarr");
    assert_eq!(
        server.decided(SALTBOX, &Condition::Role(role("sonarr"))),
        (Holds, Some(plain))
    );
}

/// One pattern condition reads at most its entries across all of a
/// role's instances, and spends what it read from the run's.
#[test]
fn a_role_patterns_budget_is_shared_by_its_instances() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\n",
        &[("roles/sonarr/meta/saltbox_role.yml", &multi_role("sonarr"))],
    );
    for instance in ["sonarr", "sonarr-4k"] {
        let folder = server.folder(instance);
        for n in 0..3 {
            file(&folder, &format!("f{n}"));
        }
    }
    let none = Condition::FileMatch(pattern(Base::Role(role("sonarr")), &[".*\\.none"]));
    let decided = |entries: usize| {
        let context = Context::new(&Checkouts::new(server.root.path(), None));
        let before = context.remaining();
        let verdict =
            super::decide_capped(std::slice::from_ref(&none), &context, SALTBOX, entries).verdict;
        (verdict, before - context.remaining())
    };
    assert_eq!(decided(4), (Unknown, 4), "the second instance reads one");
    assert_eq!(decided(6), (Fails, 6), "both read in full");
}

/// A placeholder's shape is `{word}` or `{word:…}` with no `}` after the
/// colon (the spec's "Paths and patterns"), so a first component with
/// one more `}` is of no placeholder's shape (`ANN-C020`), not a bad role
/// name or an unknown placeholder.
#[test]
fn a_brace_after_the_colon_is_no_placeholder() {
    for value in ["{role:a}b}/x", "{appdata:x}y}"] {
        assert_eq!(
            code(&format!("      - folder: \"{value}\"\n")),
            "ANN-C020",
            "{value}"
        );
    }
    // Only `}` is kept out: a `:` or `{` after the colon is still a role name's.
    assert_eq!(code("      - folder: \"{role:a:b}/x\"\n"), "ANN-C025");
    assert_eq!(code("      - folder: \"/srv/{a}b}\"\n"), "ANN-C024");
}

fn variable(name: &str) -> Condition {
    Condition::Variable(VariableName(name.to_string()))
}

#[test]
fn a_variable_names_a_key() {
    assert_eq!(
        valid(
            "      - variable: whisparr_paths_location\n      \
             - variable: \"sonarr-4k_paths_location\"\n      - variable: _x9\n"
        ),
        vec![
            variable("whisparr_paths_location"),
            variable("sonarr-4k_paths_location"),
            variable("_x9"),
        ]
    );
}

#[test]
fn a_variable_name_that_isnt_one_is_c060() {
    let long = "a".repeat(256);
    for name in [
        "\"1abc\"",
        "\"a b\"",
        "\"a.b\"",
        "\"-a\"",
        "\"\u{e9}t\u{e9}\"",
        "\"a{b}\"",
        &long,
    ] {
        let body = format!("      - variable: {name}\n");
        assert_eq!(code(&body), codes::VARIABLE_NAME, "{name}");
    }
    assert_eq!(
        invalid("      - variable: \"a.b\"\n"),
        "conditions[0].variable: `a.b` isn't a variable name: an ASCII letter or `_`, \
         then letters, digits, `_` and `-`, at most 255 bytes"
    );
    let fits = "a".repeat(255);
    assert_eq!(
        valid(&format!("      - variable: {fits}\n")),
        vec![variable(&fits)]
    );
    assert_eq!(code("      - variable: yes\n"), codes::NOT_A_STRING);
    assert_eq!(
        invalid("      - variable: \"\"\n"),
        "conditions[0].variable: is empty"
    );
}

/// `variable: <name>`'s verdict against an inventory holding `text`.
fn variable_verdict(text: Option<&str>, name: &str) -> Verdict {
    let (_dir, context) = inventory(text);
    let condition = variable(name);
    super::decide(
        std::slice::from_ref(&condition),
        &context,
        crate::Checkout::Saltbox,
    )
    .verdict
}

#[test]
fn a_variable_holds_when_localhost_yml_sets_it_whatever_the_value() {
    let name = "whisparr_paths_location";
    for text in [
        "whisparr_paths_location: /data/whisparr\n",
        "whisparr_paths_location:\n",
        "whisparr_paths_location: ~\n",
        "whisparr_paths_location: \"\"\n",
        "whisparr_paths_location: yes\n",
        "whisparr_paths_location: [a, b]\n",
        "whisparr_paths_location: {a: 1}\n",
        "whisparr_paths_location: !unsafe \"{{ x }}\"\n",
        "whisparr_paths_location: 1\n<<: {other: 2}\n",
    ] {
        assert_eq!(variable_verdict(Some(text), name), Holds, "{text}");
    }
}

#[test]
fn a_variable_fails_when_localhost_yml_doesnt_set_it() {
    let name = "whisparr_paths_location";
    assert_eq!(variable_verdict(None, name), Fails, "no file");
    assert_eq!(variable_verdict(Some(""), name), Fails, "empty file");
    for text in [
        "other: 1\n",
        "nested:\n  whisparr_paths_location: /x\n",
        "Whisparr_paths_location: /x\n",
        "whisparr_paths_location_x: /x\n",
    ] {
        assert_eq!(variable_verdict(Some(text), name), Fails, "{text}");
    }
    assert_eq!(
        variable_verdict(
            Some("sonarr_4k_paths_location: /x\n"),
            "sonarr-4k_paths_location"
        ),
        Fails,
        "matched exactly as written"
    );
    assert_eq!(
        variable_verdict(Some("yes: 1\n"), "yes"),
        Fails,
        "a YAML 1.1 bool key is no variable"
    );
}

#[test]
fn a_variable_is_unknown_when_sb_cant_read_localhost_yml_exactly() {
    let name = "whisparr_paths_location";
    for text in [
        "a: 1\na: 2\n",
        "- a list\n",
        "whisparr_paths_location: \"/x\n",
        "<<: {whisparr_paths_location: /x}\n",
        "? [a]\n: 1\n",
        // A tag Ansible's loader has no constructor for fails the file.
        "whisparr_paths_location: !custom x\n",
        // A key sb can't read as a string, which may be the name.
        "k: &k whisparr_paths_location\n*k: /x\n",
        "!!str whisparr_paths_location: /x\n",
    ] {
        assert_eq!(variable_verdict(Some(text), name), Unknown, "{text}");
    }
    let (dir, context) = inventory(None);
    let file = dir.path().join("inventories/host_vars/localhost.yml");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    std::fs::write(&file, b"whisparr_paths_location: /srv/\xFF\n").expect("inventory");
    let condition = variable(name);
    assert_eq!(
        super::decide(
            std::slice::from_ref(&condition),
            &context,
            crate::Checkout::Saltbox
        )
        .verdict,
        Unknown,
        "not UTF-8"
    );
}

#[test]
fn a_variable_doesnt_need_the_all_yml_guard() {
    let (dir, context) = inventory(Some("whisparr_paths_location: /x\n"));
    std::fs::remove_file(dir.path().join("inventories/group_vars/all.yml")).expect("remove");
    assert_eq!(context.appdata(), None, "the guard trips for appdata");
    let condition = variable("whisparr_paths_location");
    let decision = super::decide(
        std::slice::from_ref(&condition),
        &context,
        crate::Checkout::Saltbox,
    );
    assert_eq!(decision.verdict, Holds);
    let deciding = decision.deciding.expect("a leaf");
    assert_eq!(
        (deciding.condition.kind(), deciding.condition.value()),
        ("variable", "whisparr_paths_location".to_string())
    );
    assert_eq!(deciding.path, None, "no path, and never the value");
}

#[test]
fn a_variable_names_no_role() {
    let list = valid(
        "      - any:\n          - variable: sonarr_paths_location\n          - role: sonarr\n",
    );
    assert_eq!(
        named_roles(&list),
        vec![("conditions[0].any[1].role".to_string(), "sonarr")]
    );
}

static PLACEHOLDER_RE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^\{[a-z_]+(?::[^}]*)?\}$").expect("regex"));

fn placeholder_input_strategy() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::prelude::*;
    prop_oneof![
        // Structured valid placeholders without argument.
        "[a-z_]{1,12}".prop_map(|name| format!("{{{name}}}")),
        // Structured valid placeholders with arbitrary non-`}` argument.
        ("[a-z_]{1,12}", "[^}]{0,12}").prop_map(|(name, arg)| format!("{{{name}:{arg}}}")),
        // Malformed / near-miss brace inputs (uppercase, digits, extra braces, empty).
        "[a-zA-Z0-9_:{}\\-/ ]{0,16}".prop_map(|inner| format!("{{{inner}}}")),
        // Arbitrary character strings including non-ASCII.
        proptest::collection::vec(
            proptest::sample::select(vec![
                '{', '}', ':', 'a', 'z', '_', 'A', '0', '-', '/', ' ', '日',
            ]),
            0..24,
        )
        .prop_map(|chars| chars.into_iter().collect()),
    ]
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..proptest::prelude::ProptestConfig::default()
    })]

    /// `placeholder` matches the documented grammar `^\{[a-z_]+(?::[^}]*)?\}$`
    /// across valid placeholders, near-miss brace inputs, and arbitrary strings
    /// including non-ASCII bytes (ADR-040).
    #[test]
    fn placeholder_matches_spec_grammar_for_arbitrary_strings(
        input in placeholder_input_strategy(),
    ) {
        let expected = PLACEHOLDER_RE.is_match(&input);
        let got = super::placeholder(&input);
        proptest::prop_assert_eq!(got.is_some(), expected, "input={:?} got={:?}", input, got);
        if let Some(inner) = got {
            proptest::prop_assert_eq!(inner, &input[1..input.len() - 1]);
        }
    }
}
