use super::*;

/// The value `text` resolves to, as a plain scalar.
fn value(text: &str) -> String {
    match resolve(text) {
        Resolved::Null => "null".to_string(),
        Resolved::Bool(value) => format!("bool {value}"),
        Resolved::Int(value) => format!("int {value}"),
        Resolved::Uint(value) => format!("uint {value}"),
        Resolved::Float(value) => format!("float {value}"),
        Resolved::Str => format!("str {text}"),
    }
}

/// serde-saphyr 2.0.0's answers for each form, taken from its
/// `from_str` into `serde_json::Value` (the differential harness of
/// ADR-028).
#[test]
fn plain_scalars_resolve_as_serde_saphyr_resolved_them() {
    for (text, expected) in [
        ("", "null"),
        ("~", "null"),
        ("nUlL", "null"),
        ("yes", "bool true"),
        ("ON", "bool true"),
        ("Y", "bool true"),
        ("True", "bool true"),
        ("no", "bool false"),
        ("Off", "bool false"),
        ("n", "bool false"),
        ("FALSE", "bool false"),
        ("0", "uint 0"),
        ("-0", "int 0"),
        ("+5", "uint 5"),
        ("-5", "int -5"),
        ("1_000", "uint 1000"),
        ("0x1F", "uint 31"),
        ("0Xff", "uint 255"),
        ("-0x10", "int -16"),
        ("0o17", "uint 15"),
        ("0O7", "uint 7"),
        ("0b101", "uint 5"),
        ("0B1", "uint 1"),
        ("18446744073709551615", "uint 18446744073709551615"),
        ("-9223372036854775808", "int -9223372036854775808"),
        // Past i64 or u64: a float.
        ("-9223372036854775809", "float -9223372036854776000"),
        ("18446744073709551616", "float 18446744073709552000"),
        // A leading zero is no whole number: a float.
        ("017", "float 17"),
        ("-017", "float -17"),
        ("1.5", "float 1.5"),
        (".5", "float 0.5"),
        ("5.", "float 5"),
        ("1e3", "float 1000"),
        ("+.inf", "float inf"),
        (".INF", "float inf"),
        ("-.inf", "float -inf"),
        ("1e999", "float inf"),
        ("-1e999", "float -inf"),
        (".NaN", "float NaN"),
        // Rust's spellings that aren't YAML's: text.
        ("inf", "str inf"),
        ("nan", "str nan"),
        ("infinity", "str infinity"),
        ("_1", "str _1"),
        ("1_", "str 1_"),
        ("1__0", "str 1__0"),
        ("0x", "str 0x"),
        ("0x_1", "str 0x_1"),
        ("0b2", "str 0b2"),
        ("0o8", "str 0o8"),
        ("0xg", "str 0xg"),
        ("--5", "str --5"),
        ("+-5", "str +-5"),
        ("yes please", "str yes please"),
    ] {
        assert_eq!(value(text), expected, "{text:?}");
    }
}

#[test]
fn whole_numbers_read_where_one_belongs() {
    assert_eq!(unsigned(" 7 "), Some(7));
    assert_eq!(unsigned("0x10"), Some(16));
    assert_eq!(unsigned("-0"), None);
    assert_eq!(unsigned("-1"), None);
    assert_eq!(unsigned("18446744073709551616"), None);
    assert_eq!(unsigned("1.0"), None);
    assert_eq!(whole("340282366920938463463374607431768211456"), None);
}

#[test]
fn booleans_are_yaml_1_1_trimmed() {
    assert_eq!(boolean(" yes\n"), Some(true));
    assert_eq!(boolean("\toff"), Some(false));
    assert_eq!(boolean("maybe"), None);
    assert_eq!(boolean(""), None);
}

/// Only a plain scalar is null.
#[test]
fn null_is_plain() {
    assert!(is_null("~", ScalarStyle::Plain));
    assert!(!is_null("~", ScalarStyle::SingleQuoted));
    assert!(!is_null("", ScalarStyle::DoubleQuoted));
    assert!(!is_null("nil", ScalarStyle::Plain));
}

/// The error for `text`, as shown.
fn refused(text: &str) -> String {
    from_str::<serde::de::IgnoredAny>(text)
        .expect_err("refused")
        .to_string()
}

#[test]
fn characters_yaml_does_not_allow_are_refused_where_they_stand() {
    assert_eq!(
        refused("a: 1\nb: x\u{1}\n"),
        "syntax error: U+0001, a character YAML doesn't allow at line 2, column 5"
    );
    assert_eq!(
        refused("a:\r\n é\u{7f}"),
        "syntax error: U+007F, a character YAML doesn't allow at line 2, column 3"
    );
    assert_eq!(
        refused("a: 1\rb: \u{9f}"),
        "syntax error: U+009F, a character YAML doesn't allow at line 2, column 4"
    );
    assert_eq!(
        refused("a: \u{80}"),
        "syntax error: U+0080, a character YAML doesn't allow at line 1, column 4"
    );
    assert_eq!(
        refused("a: \u{ffff}"),
        "syntax error: U+FFFF, a character YAML doesn't allow at line 1, column 4"
    );
    assert_eq!(
        refused("a: \u{fffe}"),
        "syntax error: U+FFFE, a character YAML doesn't allow at line 1, column 4"
    );
    assert_eq!(
        refused("# a\u{feff}\n"),
        "syntax error: U+FEFF, a byte order mark, is allowed only as the file's first \
         character at line 1, column 4"
    );
    // Tab, the line breaks, NEL, a no-break space, U+FFFD and a byte
    // order mark first are text.
    assert!(from_str::<serde::de::IgnoredAny>("\u{feff}a: \"\t\u{85}\u{a0}\u{fffd}\"\r\n").is_ok());
}

/// A long mapping's keys move from the list to the set; a duplicate
/// is found in either.
#[test]
fn a_duplicate_is_found_in_a_long_mapping() {
    let keys = |count: usize, again: &str| {
        let mut text = String::new();
        for i in 0..count {
            text.push('k');
            text.push_str(&i.to_string());
            text.push_str(": 1\n");
        }
        text.push_str(again);
        text
    };
    assert!(from_str::<serde::de::IgnoredAny>(&keys(FEW, "")).is_ok());
    assert!(from_str::<serde::de::IgnoredAny>(&keys(FEW * 3, "")).is_ok());
    for count in [FEW - 1, FEW, FEW * 3] {
        let message = refused(&keys(count, "k0: 2\n"));
        assert_eq!(
            message,
            format!("duplicate key `k0` at line {}, column 1", count + 1)
        );
    }
}

#[test]
fn the_limits_are_serde_saphyrs() {
    let deep = |levels: usize| format!("a: {}{}\n", "[".repeat(levels - 1), "]".repeat(levels - 1));
    assert!(from_str::<serde::de::IgnoredAny>(&deep(MAX_DEPTH)).is_ok());
    assert_eq!(
        refused(&deep(MAX_DEPTH + 1)),
        format!(
            "nested deeper than 64 levels at line 1, column {}",
            4 + MAX_DEPTH - 1
        )
    );
    // The root mapping, its key and the list are three nodes.
    let wide = |items: usize| format!("a: [{}]\n", vec!["1"; items].join(","));
    assert!(from_str::<serde::de::IgnoredAny>(&wide(MAX_NODES - 3)).is_ok());
    assert!(refused(&wide(MAX_NODES - 2)).starts_with("more than 250000 nodes at line 1, column "));
}
