use std::fmt::Write as _;

use super::*;
use saphyr::{ScalarStyle, YamlDataOwned};

fn root(text: &str) -> MarkedYamlOwned {
    parse("test.yml", text).unwrap_or_else(|issues| panic!("{issues:?}"))
}

fn issues(text: &str) -> Vec<String> {
    parse("test.yml", text)
        .expect_err("parses")
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn keys(node: &MarkedYamlOwned) -> Vec<String> {
    let YamlDataOwned::Mapping(map) = &node.data else {
        panic!("not a mapping: {node:?}");
    };
    map.keys()
        .map(|key| match &key.data {
            YamlDataOwned::Representation(text, ..) => text.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_mapping_keeps_positions_and_source_text() {
    let node = root("a: 017\nb:\n  c: 'x'\n");
    assert_eq!(keys(&node), ["a", "b"]);
    let YamlDataOwned::Mapping(map) = &node.data else {
        panic!("mapping");
    };
    let (key, value) = map.iter().next().expect("a");
    assert_eq!((key.span.start.line(), key.span.start.col()), (1, 0));
    assert_eq!((value.span.start.line(), value.span.start.col()), (1, 3));
    assert_eq!(
        value.data,
        YamlDataOwned::Representation("017".into(), ScalarStyle::Plain, None)
    );
}

/// As sb-go: an empty file has every required key missing.
#[test]
fn empty_files_are_empty_mappings() {
    for text in ["", "# only a comment\n", "---\n", "~\n", "null\n"] {
        assert_eq!(keys(&root(text)), Vec::<String>::new(), "{text:?}");
    }
}

#[test]
fn a_root_that_is_not_a_mapping_is_one_issue() {
    assert_eq!(
        issues("- a\n- b\n"),
        ["test.yml:1:1: the file must be a mapping of keys, not a sequence"]
    );
    assert_eq!(
        issues("hello\n"),
        ["test.yml:1:1: the file must be a mapping of keys, not a scalar"]
    );
}

#[test]
fn a_syntax_error_is_one_issue_with_its_position() {
    let found = issues("a: 1\nb: [2\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("test.yml:3:1: syntax error: "),
        "{found:?}"
    );
}

/// One document, as Ansible's loader reads it (decision 38; yaml.v3
/// read the first): a second is refused at its start, even a broken
/// one; an end marker alone is no document.
#[test]
fn a_second_document_is_refused() {
    let second = "syntax error: a second document (Ansible reads one document per file)";
    assert_eq!(
        issues("a: 1\n---\nb: 2\n"),
        [format!("test.yml:2:1: {second}")]
    );
    assert_eq!(
        issues("a: 1\n---\nb: [\n"),
        [format!("test.yml:2:1: {second}")]
    );
    assert_eq!(keys(&root("a: 1\n...\n")), ["a"]);
}

/// saphyr doesn't follow merge keys (yaml.v3 does): `<<` stays a key,
/// which the rules then report as unknown.
#[test]
fn merge_keys_stay_keys() {
    let node = root("base: &b\n  x: 1\nuse:\n  <<: *b\n");
    let YamlDataOwned::Mapping(map) = &node.data else {
        panic!("mapping");
    };
    let used = map.values().nth(1).expect("use");
    assert_eq!(keys(used), ["<<"]);
}

#[test]
fn every_duplicate_is_reported_with_the_first_position() {
    assert_eq!(
        issues("a: 1\nb: 2\na: 3\na: 4\n"),
        [
            "test.yml:3:1: a: duplicate key (also at line 1, column 1)",
            "test.yml:4:1: a: duplicate key (also at line 1, column 1)",
        ]
    );
}

/// A key repeated many times costs one short issue per repeat, not a
/// list of every earlier one (10,000 repeats took 102 s and 5.8 GB).
#[test]
fn many_repeats_stay_linear() {
    let text = "a: 1\n".repeat(10_000);
    let found = issues(&text);
    assert_eq!(found.len(), 9_999);
    assert_eq!(
        found.last().map(String::as_str),
        Some("test.yml:10000:1: a: duplicate key (also at line 1, column 1)")
    );
    // Each issue is about 61 bytes here; the old list made the last
    // one alone about 220 KB.
    let total: usize = found.iter().map(String::len).sum();
    assert!(total < 9_999 * 100, "{total}");
}

#[test]
fn duplicates_carry_their_key_path() {
    assert_eq!(
        issues("x:\n  a: 1\n  a: 2\nl:\n  - k: 1\n    k: 2\n"),
        [
            "test.yml:3:3: x.a: duplicate key (also at line 2, column 3)",
            "test.yml:6:5: l[0].k: duplicate key (also at line 5, column 5)",
        ]
    );
}

/// yaml.v3 compares keys by their text, whatever the quoting.
#[test]
fn quoting_does_not_hide_a_duplicate() {
    assert_eq!(
        issues("a: 1\n'a': 2\n1: x\n\"1\": y\n"),
        [
            "test.yml:2:1: a: duplicate key (also at line 1, column 1)",
            "test.yml:4:1: 1: duplicate key (also at line 3, column 1)",
        ]
    );
}

#[test]
fn the_same_key_in_different_mappings_is_fine() {
    assert_eq!(
        keys(&root("x:\n  a: 1\ny:\n  a: 2\nl:\n  - a: 1\n  - a: 2\n")),
        ["x", "y", "l"]
    );
}

/// A collection key is refused before its own duplicates, and an
/// alias key isn't the text key it stands beside.
#[test]
fn collection_keys_are_walked() {
    assert_eq!(
        issues("? {k: 1, k: 2}\n: v\n"),
        ["test.yml:1:3: syntax error: a mapping key must be a scalar, not a collection"]
    );
    let node = root("a: &n x\n*n : y\n");
    assert_eq!(keys(&node).len(), 2);
}

/// Errors saphyr's loader keeps to itself (an alias expansion past its
/// budget, here) are the file's issue, not an empty file.
#[test]
fn a_loader_error_is_an_issue() {
    let mut text = String::from("a: &a [x, x, x, x, x, x, x, x, x, x]\n");
    for level in 1..8 {
        let prev = level - 1;
        let _ = writeln!(
            text,
            "l{level}: &l{level} [*{p}, *{p}, *{p}, *{p}, *{p}, *{p}, *{p}, *{p}, *{p}, *{p}]",
            p = if prev == 0 {
                "a".to_string()
            } else {
                format!("l{prev}")
            }
        );
    }
    text.push_str("required: 1\n");
    let found = issues(&text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("syntax error: "), "{found:?}");
}

/// Nesting past cli-core's limit (`yaml::MAX_DEPTH`, under the depth
/// Ansible's loader takes) is refused before the loader, where it
/// goes too deep; at the limit the tree loads, on the deep stack.
#[test]
fn nesting_too_deep_is_refused() {
    let over = format!("a:\n {}x\n", "- ".repeat(yaml::MAX_DEPTH));
    assert_eq!(
        issues(&over),
        [format!(
            "test.yml:2:{}: syntax error: nested deeper than {} levels",
            2 + 2 * (yaml::MAX_DEPTH - 1),
            yaml::MAX_DEPTH
        )]
    );
    // The root mapping and the sequences: exactly the limit.
    let fine = format!("a:\n {}x\n", "- ".repeat(yaml::MAX_DEPTH - 1));
    let loaded = yaml::with_stack(yaml::MAX_DEPTH, || keys(&root(&fine))).expect("runs");
    assert_eq!(loaded, ["a"]);
}

/// An alias copies its anchor's whole subtree into the loaded tree, so
/// a chain of deep anchors counts its full depth: refused, not loaded
/// into a stack overflow.
#[test]
fn aliases_count_toward_the_depth() {
    let third = yaml::MAX_DEPTH / 3 + 1;
    let mut text = String::new();
    for k in 0..3 {
        let inner = if k == 0 {
            "x".to_string()
        } else {
            format!("*a{}", k - 1)
        };
        let _ = writeln!(text, "a{k}: &a{k}\n  {}{inner}", "- ".repeat(third));
    }
    let found = issues(&text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].ends_with(&format!("nested deeper than {} levels", yaml::MAX_DEPTH)),
        "{found:?}"
    );
    // Two such anchors stay within the limit.
    let two: String = text.lines().take(4).flat_map(|l| [l, "\n"]).collect();
    let loaded = yaml::with_stack(yaml::MAX_DEPTH, || keys(&root(&two))).expect("runs");
    assert_eq!(loaded, ["a0", "a1"]);
}

/// Each sequence item has its own index in a duplicate's path.
#[test]
fn a_later_item_has_its_index() {
    assert_eq!(
        issues("l:\n  - a: 1\n  - k: 1\n    k: 2\n"),
        ["test.yml:4:5: l[1].k: duplicate key (also at line 3, column 5)"]
    );
}

/// An alias exactly at the depth limit loads; one level deeper doesn't.
#[test]
fn an_alias_at_the_limit_loads() {
    let anchor = format!("a: &a\n  {}x\n", "- ".repeat(yaml::MAX_DEPTH - 1));
    let loaded = yaml::with_stack(yaml::MAX_DEPTH, || keys(&root(&format!("{anchor}b: *a\n"))))
        .expect("runs");
    assert_eq!(loaded, ["a", "b"]);
    let found = issues(&format!("{anchor}b: [*a]\n"));
    assert_eq!(
        found,
        [format!(
            "test.yml:3:5: syntax error: nested deeper than {} levels",
            yaml::MAX_DEPTH
        )]
    );
}

/// A collection key, which a quoted key could once pass for, is
/// refused before any duplicate compares it (decision 38).
#[test]
fn a_text_key_never_matches_a_collection_key() {
    assert_eq!(
        issues("\"\\0mapping\": 1\n? {a: 1}\n: 2\n"),
        ["test.yml:2:3: syntax error: a mapping key must be a scalar, not a collection"]
    );
}

/// Duplicates come out by position, a later mapping's before an
/// earlier one's end.
#[test]
fn duplicates_come_out_by_position() {
    let found = issues("a:\n  k: 1\n  b:\n    z: 1\n    z: 2\n  k: 2\n");
    assert_eq!(
        found,
        [
            "test.yml:5:5: a.b.z: duplicate key (also at line 4, column 5)",
            "test.yml:6:3: a.k: duplicate key (also at line 2, column 3)",
        ]
    );
}

/// yaml.v3 compares alias keys by their anchor, and collection keys by
/// kind alone (their text is empty).
#[test]
fn alias_and_collection_keys_compare_as_yaml_v3() {
    assert_eq!(
        issues("a: &x k\n*x : 1\n*x : 2\n"),
        ["test.yml:3:1: <alias>: duplicate key (also at line 2, column 1)"]
    );
    // Collection keys are refused at the first (decision 38).
    assert_eq!(
        issues("? [a]\n: 1\n? [b]\n: 2\n"),
        ["test.yml:1:3: syntax error: a mapping key must be a scalar, not a collection"]
    );
}

/// An alias key and the key it stands for aren't duplicates to yaml.v3
/// (different kinds), so the loader doesn't decide that either.
#[test]
fn an_alias_key_does_not_duplicate_its_text() {
    // The later value wins, as in the Go map yaml.v3 decodes into.
    assert_eq!(keys(&root("a: &n x\nx: 1\n*n : 2\n")), ["a", "x"]);
}

/// An empty key gets `""` in its path, not nothing.
#[test]
fn an_empty_key_is_named() {
    assert_eq!(
        issues("x:\n  '': 1\n  '': 2\n"),
        ["test.yml:3:3: x.\"\": duplicate key (also at line 2, column 3)"]
    );
}

/// An empty file's root sits at 1:1, as everything else does.
#[test]
fn an_empty_root_is_at_the_start() {
    let node = root("");
    assert_eq!((node.span.start.line(), node.span.start.col()), (1, 0));
}

/// The pre-pass pads continuation lines for saphyr (decision 28); a
/// duplicate on a padded line is reported where it is in the file.
#[test]
fn a_duplicate_on_a_padded_line_has_its_own_position() {
    assert_eq!(
        issues("a: [\n]\nb: {\nc: 1, c: 2}\n"),
        ["test.yml:4:7: b.c: duplicate key (also at line 4, column 1)"]
    );
}

/// So does a syntax error, and every node of the tree.
#[test]
fn positions_on_padded_lines_are_the_files() {
    let found = issues("a: [\nb,\nc: d: e]\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("test.yml:3:5: syntax error: "),
        "{found:?}"
    );
    let node = root("a: [\nb,\n  c]\nd: 'x\ny'\n");
    let YamlDataOwned::Mapping(map) = &node.data else {
        panic!("mapping");
    };
    let at = |n: &MarkedYamlOwned| {
        (
            n.span.start.line(),
            n.span.start.col(),
            n.span.start.index(),
            n.span.end.line(),
            n.span.end.col(),
        )
    };
    let (list, quoted) = (
        map.values().next().expect("a"),
        map.values().nth(1).expect("d"),
    );
    let YamlDataOwned::Sequence(items) = &list.data else {
        panic!("sequence");
    };
    assert_eq!(at(&items[0]), (2, 0, 5, 2, 1));
    assert_eq!(at(&items[1]), (3, 2, 10, 3, 3));
    assert_eq!(at(quoted), (4, 3, 16, 5, 2));
    let key = map.keys().nth(1).expect("d");
    assert_eq!(at(key), (4, 0, 13, 4, 1));
    // A tag's node too.
    let tagged = root("a: !unsafe [\nb]\n");
    let YamlDataOwned::Mapping(map) = &tagged.data else {
        panic!("mapping");
    };
    let YamlDataOwned::Tagged(_, inner) = &map.values().next().expect("a").data else {
        panic!("tagged");
    };
    let YamlDataOwned::Sequence(items) = &inner.data else {
        panic!("sequence");
    };
    assert_eq!(at(&items[0]), (2, 0, 13, 2, 1));
}

/// A tab Ansible's parser refuses is the file's syntax error, at the tab.
#[test]
fn a_tab_libyaml_refuses_is_a_syntax_error() {
    assert_eq!(
        issues("a: 1\n\t\nb: 2\n"),
        ["test.yml:2:1: syntax error: a tab in the indentation (YAML indents with spaces)"]
    );
    assert_eq!(keys(&root("a:\t1\n")), ["a"]);
}

/// A `:` right after a quoted key in a flow collection is a value
/// indicator to both parsers: the value's quotes are its own, whatever
/// they hold (security audit of Task 43).
#[test]
fn json_style_flow_mappings_keep_their_values() {
    let node = root("x: {\"q\":\"a #b\", \"k\":\"a:\\tb\", 'c':'k:\tv[\t'}\ny: [\"a\":\"b\"]\n");
    let YamlDataOwned::Mapping(map) = &node.data else {
        panic!("mapping");
    };
    let x = map.values().next().expect("x");
    let YamlDataOwned::Mapping(x) = &x.data else {
        panic!("x is a mapping");
    };
    let values: Vec<String> = x
        .values()
        .map(|v| match &v.data {
            YamlDataOwned::Representation(text, ..) => text.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(values, ["a #b", "a:\tb", "k:\tv[\t"]);
    assert_eq!(keys(&node), ["x", "y"]);
}

/// A second document is the issue, not the duplicates in it.
#[test]
fn a_second_document_is_refused_before_its_duplicates() {
    assert_eq!(
        issues("a: 1\n---\nb: 1\nb: 2\n"),
        ["test.yml:2:1: syntax error: a second document (Ansible reads one document per file)"]
    );
}

/// [`check`] gives [`load`]'s verdict without its tree: the same
/// issues, or none, for every kind of root, tagged or not,
/// duplicates, aliases (the loader's budget) and the cases where the
/// pre-pass rewrites the text. Every text passes the pre-pass, which
/// refuses a syntax error first.
#[test]
fn check_gives_loads_verdict() {
    let mut budget = String::from("a: &a [x, x, x, x, x, x, x, x, x, x]\n");
    for level in 1..8 {
        let prev = if level == 1 {
            "a".to_string()
        } else {
            format!("l{}", level - 1)
        };
        let _ = writeln!(
            budget,
            "l{level}: &l{level} [{}]",
            vec![format!("*{prev}"); 10].join(", ")
        );
    }
    let texts = [
        "",
        "\n",
        "# only a comment\n",
        "---\n",
        "---\n...\n",
        "--- # a comment\n",
        "~\n",
        "null\n",
        "!!null ''\n",
        "''\n",
        "foo\n",
        "&a foo\n",
        "!!str null\n",
        "42\n",
        "|\n  a block\n",
        "|\n  a block",
        "- a\n- b\n",
        "[a, b]\n",
        "{}\n",
        "!!map {}\n",
        "a: 1\nb: [1, 2]\nc: {d: e}\n",
        "a: 1\na: 2\n",
        "a: {b: 1, b: 2}\nc: [x, {d: 1, d: 2}]\n",
        "'a': 1\n\"a\": 2\n",
        "a: &x 1\nb: *x\n",
        "a: &x 1\n*x : 2\n",
        "a: &x [1]\nb: *x\nb: 3\n",
        "a:\tb\n",
        "key:\tvalue\nother: 1\n",
        "? a\n: 1\n? b\n: 2\n",
        "a: 1\n# a trailing comment",
        "!unsafe\na: 1\n",
        "! [a]\n",
        "!unsafe {a: 1}\n",
        "--- ! \na: 1\n",
        "--- ! \n- a\n",
        "&a !unsafe [a]\n",
        "!!map\na: 1\n",
        "!!seq [a]\n",
        "a: !unsafe [x]\nb: !unsafe {c: 1}\n",
        "!unsafe foo\n",
        budget.as_str(),
    ];
    for text in texts {
        let prepared =
            prepare("test.yml", text).unwrap_or_else(|issues| panic!("{text:?}: {issues:?}"));
        assert_eq!(
            check("test.yml", &prepared),
            load("test.yml", &prepared).map(|_| ()),
            "{text:?}"
        );
    }
}

/// Each issue's kind, in order.
fn kinds(text: &str) -> Vec<Kind> {
    parse("test.yml", text)
        .expect_err("parses")
        .iter()
        .map(|issue| issue.kind)
        .collect()
}

/// Each kind of issue the YAML entry gives is its own.
#[test]
fn each_issue_has_its_kind() {
    assert_eq!(kinds("a: [\n"), [Kind::Syntax]);
    assert_eq!(kinds("a: !example x\n"), [Kind::Syntax]);
    assert_eq!(kinds("a: 1\na: 2\n"), [Kind::DuplicateKey]);
    assert_eq!(kinds("- a\n"), [Kind::NotAMapping]);
    assert_eq!(kinds("a: !!int x\n"), [Kind::TagMismatch]);
    assert_eq!(
        check(
            "test.yml",
            &prepare("test.yml", "b: 1\nb: 2\n").expect("prepares")
        )
        .expect_err("refused")
        .iter()
        .map(|issue| issue.kind)
        .collect::<Vec<_>>(),
        [Kind::DuplicateKey],
        "the inventory's check too"
    );
    assert_eq!(
        check("test.yml", &prepare("test.yml", "[1]\n").expect("prepares")).expect_err("refused")
            [0]
        .kind,
        Kind::NotAMapping
    );
}

/// A plain `=` or `<<` value is YAML 1.1's value or merge tag, which
/// Ansible's loader has no constructor for, so the file is refused as
/// a syntax error; a tagged value its tag doesn't fit is refused as
/// such, the value never quoted (cli-core's pre-pass, ansible-core
/// 2.22.0's `AnsibleLoader`).
#[test]
fn what_ansibles_constructor_refuses_is_refused() {
    assert_eq!(
        issues("a:\n  b: =\n"),
        [
            "test.yml:2:6: syntax error: a `=` value is YAML 1.1's value tag, which \
             Ansible's YAML loader has no constructor for (quote it, untagged or tagged \
             `!!str`)"
        ]
    );
    assert_eq!(
        issues("user:\n  pass: !!int s3cret-value\n"),
        [
            "test.yml:2:9: a value that doesn't fit its tag `!!int` (Ansible's YAML loader \
          refuses it)"
        ]
    );
    for text in [
        "=: 1\n",
        "<<: {b: 1}\na: '='\n",
        "a: !!str <<\nb: !!int 1:30\n",
    ] {
        parse("test.yml", text).unwrap_or_else(|issues| panic!("{text}: {issues:?}"));
    }
}

#[test]
fn load_observing_sees_raw_events_in_same_pass() {
    let prepared = prepare("test.yml", "a: &x 1\nb: *x\n").expect("prepared");
    let mut saw_anchor = false;
    let mut saw_alias = false;
    let tree = load_observing("test.yml", &prepared, |event| match event {
        Event::Scalar(_, _, 1.., _) => saw_anchor = true,
        Event::Alias(_) => saw_alias = true,
        _ => {}
    })
    .expect("loads");
    assert!(saw_anchor && saw_alias);
    assert_eq!(keys(&tree), ["a", "b"]);
    // An alias used as a mapping value finishes that entry rather than
    // becoming a key, so a duplicate key after it is still caught.
    assert_eq!(
        issues("a: &x 1\nb: *x\nc: 2\nc: 3\n"),
        ["test.yml:4:1: c: duplicate key (also at line 3, column 1)"]
    );
}
