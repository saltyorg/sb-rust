use super::*;
use crate::announcements::{Announcement, applies, parse_file};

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
            Condition::FolderMatch(path(Base::Appdata, &["(delugevpn|qbittorrentvpn)\\d*"])),
            Condition::FileMatch(path(Base::Root, &["srv", "[a-z]+", "x\\.conf"])),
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
         file_match, role, any, all and not"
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
        vec![Condition::FolderMatch(path(Base::Root, &["srv", "a{2,3}"]))]
    );
}

#[test]
fn a_role_name_is_lower_case_letters_digits_and_underscores() {
    assert_eq!(
        invalid("      - role: \"Sonarr\"\n"),
        "conditions[0].role: `Sonarr` isn't a role name (lower-case letters, digits and _)"
    );
    assert_eq!(
        invalid("      - folder: \"{role:sonarr-4k}/x\"\n"),
        "conditions[0].folder: `sonarr-4k` isn't a role name (lower-case letters, digits and _)"
    );
    assert_eq!(
        invalid("      - folder: \"{role:}/x\"\n"),
        "conditions[0].folder: `` isn't a role name (lower-case letters, digits and _)"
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
         file_match, role, any, all and not"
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
/// directory), so the old gate hides it.
fn legacy_hidden(dir: &tempfile::TempDir, conditions: Conditions) -> Announcement {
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
    let entry = legacy_hidden(&dir, Conditions::Unknown("the file's version".to_string()));
    assert!(applies(crate::Checkout::Saltbox, &entry));
    assert!(!applies(
        crate::Checkout::Saltbox,
        &legacy_hidden(&dir, Conditions::None)
    ));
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
        "under a file can't be checked, as the legacy gate says"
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
fn placeholders_patterns_and_roles_are_not_resolved_yet() {
    for condition in [
        Condition::Folder(path(Base::Appdata, &["x"])),
        Condition::File(path(Base::Role(role("sonarr")), &["config.xml"])),
        Condition::FolderMatch(path(Base::Root, &["srv", "a+"])),
        Condition::FileMatch(path(Base::Root, &["srv", "a+"])),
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
        Condition::FileMatch(path(Base::Root, &["x"])).kind(),
        "file_match"
    );
}

#[test]
fn conditions_decide_an_entry_over_the_legacy_keys() {
    let dir = scene();
    let repo = crate::Checkout::Saltbox;
    // The legacy folder is missing; the conditions hold: shown.
    let entry = legacy_hidden(&dir, Conditions::Valid(vec![answering(&dir, Holds)]));
    assert!(applies(repo, &entry));
    let entry = legacy_hidden(&dir, Conditions::Valid(vec![answering(&dir, Unknown)]));
    assert!(applies(repo, &entry), "unknown is shown");
    let entry = Announcement {
        conditions: Conditions::Valid(vec![answering(&dir, Fails)]),
        ..Default::default()
    };
    assert!(!applies(repo, &entry), "failing conditions hide it");
}
