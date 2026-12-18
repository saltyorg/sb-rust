use super::*;
use saphyr_parser::Parser;

fn at() -> Marker {
    Marker::new(0, 1, 0)
}

/// Only what the loader's decisions need is built: a plain nested
/// collection isn't, one in a key's place or under an anchor is, and
/// so is everything inside a kept one.
#[test]
fn only_what_decides_is_kept() {
    let mut reader = Reader::default();
    reader.open(true, 0, None, at());
    reader.open(true, 0, None, at());
    assert!(reader.stack[1].node.is_some(), "a key's place");
    reader.stack[0].key = Some((YamlOwned::Value(ScalarOwned::Null), at()));
    reader.open(false, 0, None, at());
    assert!(reader.stack[2].node.is_some(), "inside a kept one");
    let mut reader = Reader::default();
    reader.open(true, 0, None, at());
    reader.stack[0].key = Some((YamlOwned::Value(ScalarOwned::Null), at()));
    reader.open(true, 0, None, at());
    assert!(reader.stack[1].node.is_none(), "a value");
    reader.open(false, 3, None, at());
    assert!(reader.stack[2].node.is_some(), "anchored");
    assert!(!reader.stack[2].wants_key(), "a sequence takes no key");

    // `needs_scalar` skips discarded values while keeping keys, anchors,
    // kept collections, and the root mapping's `server_appdata_path`.
    let mut reader = Reader::default();
    assert!(!reader.needs_scalar(0), "unanchored root scalar");
    assert!(reader.needs_scalar(1), "anchored root scalar");
    reader.open(false, 0, None, at());
    assert!(!reader.needs_scalar(0), "unkept sequence item");
    let mut reader = Reader::default();
    reader.open(true, 0, None, at());
    assert!(reader.needs_scalar(0), "mapping key");
    reader.stack[0].key = Some((YamlOwned::Value(ScalarOwned::String("other".into())), at()));
    assert!(!reader.needs_scalar(0), "unkept mapping non-KEY value");
    reader.stack[0].key = Some((YamlOwned::Value(ScalarOwned::String(KEY.into())), at()));
    assert!(reader.needs_scalar(0), "root mapping KEY value");
    reader.open(true, 0, None, at());
    reader.stack[1].key = Some((YamlOwned::Value(ScalarOwned::String(KEY.into())), at()));
    assert!(!reader.needs_scalar(0), "nested mapping KEY value");
    let mut tagged = Reader::default();
    tagged.open(
        true,
        0,
        Some(Cow::Owned(Tag {
            handle: "!".into(),
            suffix: "custom".into(),
        })),
        at(),
    );
    tagged.stack[0].key = Some((YamlOwned::Value(ScalarOwned::String(KEY.into())), at()));
    assert!(!tagged.needs_scalar(0), "non-core-tagged root KEY value");
}

/// An alias to no anchor is the loader's `BadValue`; the budget runs
/// out inside a mapping as in a sequence.
#[test]
fn aliases_copy_within_the_budget() {
    use std::fmt::Write as _;
    let mut reader = Reader::default();
    assert_eq!(reader.resolve_alias(7, at()), YamlOwned::BadValue);
    std::assert_matches!(reader.error, None);

    let mut text = String::from("a: &m {");
    for i in 0..20_000 {
        write!(text, "k{i}: v, ").expect("a String");
    }
    text.push_str("}\n");
    for i in 0..3 {
        writeln!(text, "c{i}: *m").expect("a String");
    }
    // Only anchored nodes are copied for aliases.
    let mut plain = Reader::default();
    Parser::new_from_str("a: [1, {b: 2}]\n")
        .load(&mut plain, false)
        .expect("parses");
    assert!(plain.anchors.is_empty());

    let mut reader = Reader::default();
    Parser::new_from_str(&text)
        .load(&mut reader, false)
        .expect("parses");
    let err = reader.finish().expect_err("over the budget");
    assert_eq!(err.marker().line(), 4);
    assert!(err.info().contains("alias expansion"), "{}", err.info());
}
