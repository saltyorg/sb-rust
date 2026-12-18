use super::*;
use std::path::PathBuf;

fn release(version_id: &str) -> Release {
    Release::parse(version_id).expect("a supported release")
}

fn unit() -> UnitName {
    UnitName::new("a").expect("a unit name")
}

/// The coredump group: the one carrying the coredump `MESSAGE_ID`.
fn coredump(groups: &[Group]) -> &Group {
    groups
        .iter()
        .find(|g| g.iter().any(|t| t == &[COREDUMP_MESSAGE_ID.to_vec()]))
        .expect("a coredump group")
}

/// The coredump group's uid term.
fn uid_term(groups: &[Group]) -> Vec<String> {
    let group = coredump(groups);
    let terms: Vec<&Vec<Vec<u8>>> = group
        .iter()
        .filter(|t| t.iter().all(|v| v.starts_with(b"_UID=")))
        .collect();
    assert_eq!(terms.len(), 1, "{group:?}");
    terms[0]
        .iter()
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .collect()
}

/// Ported from the prototype's
/// `init_scope_rule_on_external_files_drops_the_coredump_uid`, re-targeted
/// to the spec's decision 4: where journalctl drops the uid term for
/// `--file`/`-D`, sb requires `_UID=0` (Difference 1). The group has
/// three terms, not two.
#[test]
fn init_scope_rule_on_external_files_requires_uid_0() {
    for source in [
        Source::Directory(PathBuf::from("/d")),
        Source::Files(vec![PathBuf::from("/f.journal")]),
    ] {
        let g = unit_groups(release("26.04"), &unit(), Some(Uid::new(998)), &source);
        assert_eq!(g[3].len(), 3, "{source:?}");
        assert_eq!(uid_term(&g), ["_UID=0"], "{source:?}");
    }
}

/// Each row is found by its own `VERSION_ID`, once; anything else is
/// refused.
#[test]
fn releases_parse_by_version_id() {
    for r in RELEASES {
        assert_eq!(Release::parse(r.version_id()), Ok(*r));
        assert_eq!(
            RELEASES
                .iter()
                .filter(|o| o.version_id() == r.version_id())
                .count(),
            1
        );
    }
    for other in ["20.04", "26.10", "", "24.04.1"] {
        assert_eq!(
            Release::parse(other),
            Err(ReleaseError::Unsupported(other.to_owned())),
            "{other}"
        );
    }
}

/// The rows keep the rules the matrix checked: `_PID=1` before 259.1,
/// init.scope after.
#[test]
fn unit_rule_per_release() {
    let has = |v: &str, term: &[u8]| {
        unit_groups(release(v), &unit(), None, &Source::Files(Vec::new()))
            .iter()
            .flatten()
            .flatten()
            .any(|p| p.as_slice() == term)
    };
    for v in ["22.04", "24.04"] {
        assert!(has(v, b"_PID=1") && !has(v, b"_SYSTEMD_CGROUP=/init.scope"));
        assert_eq!(release(v).unit_rule(), UnitRule::Pid1);
    }
    assert!(has("26.04", b"_SYSTEMD_CGROUP=/init.scope") && !has("26.04", b"_PID=1"));
    assert_eq!(release("26.04").unit_rule(), UnitRule::InitScope);
}

/// The boot step per row: systemd 249 has none; 255 and 259 order
/// boots by their newest file's tail (decision 11), 259.9 with the
/// machine its tail entry names.
#[test]
fn boot_rule_per_release() {
    assert_eq!(release("22.04").boot_rule(), BootRule::Realtime);
    assert_eq!(release("24.04").boot_rule(), BootRule::NewestTail);
    assert_eq!(
        release("26.04").boot_rule(),
        BootRule::NewestTailEntryMachine
    );
}

/// The rows' other columns, as the matrix and the tools read them.
#[test]
fn rows_name_their_systemd_and_json_shape() {
    let rows: Vec<(&str, u32, bool)> = RELEASES
        .iter()
        .map(|r| (r.version_id(), r.systemd(), r.prints_seqnum()))
        .collect();
    assert_eq!(
        rows,
        [
            ("22.04", 249, false),
            ("24.04", 255, true),
            ("26.04", 259, true)
        ]
    );
}

/// The journal spec's coredump table (decisions 1 and 4), for every
/// release, source and uid, `Some(0)` included: on 249 and 255 the term
/// is always `_UID=0`; on 259 only the local journal with a uid other
/// than 0 accepts that uid too.
#[test]
fn the_coredump_term_follows_the_table() {
    let sources = [
        Source::Local,
        Source::Directory(PathBuf::from("/d")),
        Source::Files(vec![PathBuf::from("/f.journal")]),
    ];
    let uids = [None, Some(Uid::new(0)), Some(Uid::new(998))];
    for r in RELEASES {
        for source in &sources {
            for uid in uids {
                let groups = unit_groups(*r, &unit(), uid, source);
                let local_user = r.unit_rule() == UnitRule::InitScope
                    && matches!(source, Source::Local)
                    && uid == Some(Uid::new(998));
                let want: &[&str] = if local_user {
                    &["_UID=998", "_UID=0"]
                } else {
                    &["_UID=0"]
                };
                assert_eq!(
                    uid_term(&groups),
                    want,
                    "{} {source:?} {uid:?}",
                    r.version_id()
                );
                let unit_term = vec![b"COREDUMP_UNIT=a.service".to_vec()];
                assert!(coredump(&groups).contains(&unit_term));
                assert_eq!(coredump(&groups).len(), 3);
            }
        }
    }
}

/// The whole match set of each rule, term by term, in the order
/// journalctl adds them (v249 and v259 logs-show.c; platform note,
/// "Matching"), which the forward page's seek depends on.
#[test]
fn the_unit_groups_are_journalctls() {
    let text = |groups: Vec<Group>| -> Vec<Vec<Vec<String>>> {
        groups
            .into_iter()
            .map(|g| {
                g.into_iter()
                    .map(|t| {
                        t.into_iter()
                            .map(|v| String::from_utf8(v).expect("utf-8"))
                            .collect()
                    })
                    .collect()
            })
            .collect()
    };
    let id = "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1";
    let pid1 = text(unit_groups(release("22.04"), &unit(), None, &Source::Local));
    assert_eq!(
        pid1,
        [
            vec![vec!["_SYSTEMD_UNIT=a.service"]],
            vec![vec![id], vec!["_UID=0"], vec!["COREDUMP_UNIT=a.service"]],
            vec![vec!["_PID=1"], vec!["UNIT=a.service"]],
            vec![vec!["_UID=0"], vec!["OBJECT_SYSTEMD_UNIT=a.service"]],
        ]
    );
    let init = text(unit_groups(
        release("26.04"),
        &unit(),
        Some(Uid::new(998)),
        &Source::Local,
    ));
    assert_eq!(
        init,
        [
            vec![vec!["_SYSTEMD_UNIT=a.service"]],
            vec![vec!["_SYSTEMD_CGROUP=/init.scope"], vec!["UNIT=a.service"]],
            vec![vec!["_UID=0"], vec!["OBJECT_SYSTEMD_UNIT=a.service"]],
            vec![
                vec![id],
                vec!["_UID=998", "_UID=0"],
                vec!["COREDUMP_UNIT=a.service"]
            ],
        ]
    );
}

/// The release error quotes and escapes what it was given: it comes
/// from a host file.
#[test]
fn an_unsupported_release_is_shown_escaped() {
    let e = Release::parse("2\u{1b}[31m").expect_err("unsupported");
    assert_eq!(
        e.to_string(),
        "Ubuntu release \"2\\u{1b}[31m\" isn't supported"
    );
}

/// Difference 7: a name without a dot gets `.service`; a `.service`
/// name passes unchanged; the names systemd allows in a service's name
/// pass, templates and instances included.
#[test]
fn unit_names_are_mangled_only_with_service() {
    for (given, want) in [
        ("plex", "plex.service"),
        ("plex.service", "plex.service"),
        ("a.b.service", "a.b.service"),
        // Split so the instance name doesn't read as an address.
        ("getty@tty1", concat!("getty@tty1", ".service")),
        ("getty@.service", "getty@.service"),
        ("x\\x2dy:z_w-1", "x\\x2dy:z_w-1.service"),
    ] {
        assert_eq!(
            UnitName::new(given).map(|u| u.as_str().to_owned()),
            Ok(want.to_owned()),
            "{given}"
        );
    }
}

/// Difference 7: every other form journalctl would mangle (globs,
/// other suffixes, a dot without `.service`, characters it escapes) is
/// refused, not guessed.
#[test]
fn other_unit_names_are_refused() {
    let long = "a".repeat(UNIT_NAME_MAX - ".service".len());
    for name in [
        "",
        ".service",
        "plex*",
        "pl?x.service",
        "[ab].service",
        "a.slice",
        "a.socket",
        "a.b",
        "a b",
        "a/b.service",
        "@x.service",
        "caf\u{e9}",
        long.as_str(),
    ] {
        assert_eq!(
            UnitName::new(name),
            Err(QueryError::UnitName(name.to_owned())),
            "{name:?}"
        );
    }
    let longest = "a".repeat(UNIT_NAME_MAX - 1 - ".service".len());
    assert_eq!(
        UnitName::new(&longest).expect("fits").as_str().len(),
        UNIT_NAME_MAX - 1
    );
}

/// journald's field-name rule, without the address fields.
#[test]
fn field_names_follow_journald() {
    for good in [&b"MESSAGE"[..], b"_SYSTEMD_UNIT", b"A1_", b"_", &[b'A'; 64]] {
        assert_eq!(
            FieldName::new(good).map(|f| f.as_bytes().to_vec()),
            Ok(good.to_vec())
        );
    }
    for bad in [
        &b""[..],
        b"message",
        b"1A",
        b"__CURSOR",
        b"A-B",
        b"A=B",
        b"\xc3\x89",
        &[b'A'; 65],
    ] {
        assert_eq!(
            FieldName::new(bad),
            Err(QueryError::FieldName(bad.to_vec())),
            "{bad:?}"
        );
    }
}

/// A refused name is shown quoted and escaped (security audit L5).
#[test]
fn refused_names_are_shown_escaped() {
    let field = FieldName::new(b"A\x1b]0;t\x07").expect_err("refused");
    assert_eq!(
        field.to_string(),
        "\"A\\u{1b}]0;t\\u{7}\" isn't a journal field name"
    );
    let unit = UnitName::new("a\u{1b}[2J").expect_err("refused");
    assert_eq!(
        unit.to_string(),
        "\"a\\u{1b}[2J\" isn't a service's unit name (only NAME or NAME.service)"
    );
    assert!(
        !field
            .to_string()
            .chars()
            .chain(unit.to_string().chars())
            .any(char::is_control)
    );
}

fn field(name: &str, value: &str) -> Query {
    Query::field(
        &FieldName::new(name.as_bytes()).expect("name"),
        value.as_bytes(),
    )
}

fn payloads(q: &Query) -> Vec<Vec<Vec<String>>> {
    q.groups()
        .iter()
        .map(|g| {
            g.iter()
                .map(|t| {
                    t.iter()
                        .map(|v| String::from_utf8_lossy(v).into_owned())
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// `field` is one payload; `or` adds groups; `and` is the cross
/// product of the groups, terms in order.
#[test]
fn queries_combine_as_journalctl_matches() {
    let q = field("A", "1").or(field("A", "2"));
    assert_eq!(payloads(&q), [vec![vec!["A=1"]], vec![vec!["A=2"]]]);
    let q = q.and(field("B", "3")).expect("2 groups");
    assert_eq!(
        payloads(&q),
        [
            vec![vec!["A=1"], vec!["B=3"]],
            vec![vec!["A=2"], vec!["B=3"]]
        ]
    );
    let raw = Query::field(&FieldName::new(b"M").expect("name"), b"\xff=\x00");
    assert_eq!(raw.groups(), [vec![vec![b"M=\xff=\x00".to_vec()]]]);
    assert_eq!(
        format!("{q:?}"),
        r#"Query { groups: [[["A=1"], ["B=3"]], [["A=2"], ["B=3"]]] }"#
    );
}

/// `and` builds at most 64 groups.
#[test]
fn and_refuses_past_64_groups() {
    let wide = |n: usize| (1..n).fold(field("A", "0"), |q, i| q.or(field("A", &i.to_string())));
    assert_eq!(wide(8).and(wide(8)).expect("64").groups().len(), 64);
    assert_eq!(wide(64).and(wide(1)).expect("64").groups().len(), 64);
    assert_eq!(
        wide(13).and(wide(5)),
        Err(QueryError::TooManyGroups { groups: 65 })
    );
    assert_eq!(
        wide(65).and(wide(1)),
        Err(QueryError::TooManyGroups { groups: 65 })
    );
    assert_eq!(
        QueryError::TooManyGroups { groups: 65 }.to_string(),
        "the query would have 65 groups, over the limit of 64"
    );
}

/// `Query::unit` is the release's unit rule.
#[test]
fn a_unit_query_is_the_rule() {
    let r = release("24.04");
    let q = Query::unit(&r, &unit(), None, &Source::Local);
    assert_eq!(q.groups(), unit_groups(r, &unit(), None, &Source::Local));
}

#[test]
fn uids_hold_their_value() {
    assert_eq!(Uid::new(998).get(), 998);
    assert_eq!(Uid::new(998).to_string(), "998");
}

#[test]
fn names_display_as_they_are() {
    assert_eq!(unit().to_string(), "a.service");
    assert_eq!(FieldName::new(b"_PID").expect("name").to_string(), "_PID");
}
