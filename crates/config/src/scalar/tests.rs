use super::*;
use saphyr::{MarkedYamlOwned, YamlDataOwned};

/// The float check by hand answers as regex's match of resolve.go's
/// `yamlStyleFloat`, on every short text of the characters that
/// matter.
#[test]
fn the_float_check_is_yaml_style_float() {
    let pattern = regex::Regex::new(r"^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$")
        .expect("compiles");
    for text in crate::testing::texts(&["1", "0", ".", "e", "E", "-", "+", "a", "\u{FF16}"], 6) {
        assert_eq!(
            yaml_style_float_text(&text),
            pattern.is_match(&text),
            "{text:?}"
        );
    }
}

/// The value of `v` in `v: <source>` as saphyr's loader keeps it,
/// resolved.
fn value(source: &str) -> Result<Value, String> {
    let mut loader = saphyr::YamlLoader::<MarkedYamlOwned>::default();
    loader.early_parse(false);
    let text = format!("v: {source}\n");
    saphyr_parser::Parser::new_from_str(&text)
        .load(&mut loader, false)
        .expect("parses");
    let doc = loader.into_documents().remove(0);
    let YamlDataOwned::Mapping(map) = doc.data else {
        panic!("not a mapping");
    };
    let node = map.values().next().expect("v");
    match &node.data {
        YamlDataOwned::Representation(text, style, tag) => resolve(text, *style, tag.as_ref()),
        other => panic!("not a scalar: {other:?}"),
    }
}

fn ok(source: &str) -> Value {
    value(source).unwrap_or_else(|err| panic!("{source}: {err}"))
}

fn s(text: &str) -> Value {
    Value::Str(text.to_string())
}

#[test]
fn nulls() {
    for source in ["", "~", "null", "Null", "NULL"] {
        assert_eq!(ok(source), Value::Null, "{source:?}");
    }
    assert_eq!(ok("nULL"), s("nULL"));
}

/// YAML 1.2 booleans only: yes/no/on/off/y/n stay strings in yaml.v3.
#[test]
fn booleans() {
    for source in ["true", "True", "TRUE"] {
        assert_eq!(ok(source), Value::Bool(true), "{source}");
    }
    for source in ["false", "False", "FALSE"] {
        assert_eq!(ok(source), Value::Bool(false), "{source}");
    }
    for source in ["tRUE", "yes", "Yes", "no", "on", "off", "y", "n"] {
        assert_eq!(ok(source), s(source), "{source}");
    }
}

#[test]
fn special_floats_and_merge() {
    assert!(matches!(ok(".nan"), Value::Float(f) if f.is_nan()));
    assert_eq!(ok(".inf"), Value::Float(f64::INFINITY));
    assert_eq!(ok("+.Inf"), Value::Float(f64::INFINITY));
    assert_eq!(ok("-.INF"), Value::Float(f64::NEG_INFINITY));
    assert_eq!(ok("inf"), s("inf"));
    assert_eq!(ok("<<"), s("<<"));
}

/// Go's `ParseInt(_, 0, 64)` after removing underscores: a leading 0
/// is octal, and the 0x/0o/0b prefixes work in either case.
#[test]
fn integers() {
    let cases: [(&str, i128); 21] = [
        ("0", 0),
        ("12", 12),
        ("+12", 12),
        ("-12", -12),
        ("017", 15),
        ("0_17", 15),
        ("0o17", 15),
        ("0O17", 15),
        ("0x1F", 31),
        ("0X1f", 31),
        ("-0x10", -16),
        ("+0x10", 16),
        ("+0b1", 1),
        ("0B11", 3),
        ("+1_0", 10),
        ("0b101", 5),
        ("-0b101", -5),
        ("1_000", 1000),
        // Every underscore goes, wherever it is.
        ("1__", 1),
        ("9223372036854775807", 9_223_372_036_854_775_807),
        ("-9223372036854775808", -9_223_372_036_854_775_808),
    ];
    for (source, want) in cases {
        assert_eq!(ok(source), Value::Int(want), "{source}");
    }
    // Past i64: Go's ParseUint, up to u64's maximum.
    assert_eq!(
        ok("9223372036854775808"),
        Value::Int(9_223_372_036_854_775_808)
    );
    assert_eq!(
        ok("18446744073709551615"),
        Value::Int(18_446_744_073_709_551_615)
    );
}

#[test]
fn floats() {
    let cases: [(&str, f64); 18] = [
        ("1.5", 1.5),
        ("1.", 1.0),
        (".5", 0.5),
        ("+.5", 0.5),
        ("-1.5e-3", -0.0015),
        ("1e3", 1000.0),
        ("1E3", 1000.0),
        ("1e+3", 1000.0),
        ("-.5", -0.5),
        (".5e3", 500.0),
        ("1_000.5", 1000.5),
        // An invalid octal falls through to the float pattern.
        ("08", 8.0),
        ("09.5", 9.5),
        // The `.` branch is Go's ParseFloat: underscores between digits.
        (".5_5", 0.55),
        (".1e1_0", 1e9),
        // Past u64, and below i64: floats.
        ("18446744073709551616", 18_446_744_073_709_551_616.0),
        ("-9223372036854775809", -9_223_372_036_854_775_809.0),
        // Go's ParseUint takes no sign: past i64 with a `+`, a float.
        ("+9223372036854775808", 9_223_372_036_854_775_808.0),
    ];
    for (source, want) in cases {
        assert_eq!(ok(source), Value::Float(want), "{source}");
    }
}

#[test]
fn what_stays_a_string() {
    for source in [
        "abc", "1e400", ".e3", "._5", ".5_", ".5__0", "1.0.0", "0x", "+", "12:30", "0b", "-0o",
        "0xG",
    ] {
        assert_eq!(ok(source), s(source), "{source}");
    }
}

/// (Every expectation in this module was checked against yaml.v3
/// v3.0.5 itself, decoding into `interface{}` as sb-go does.)
///
/// yaml.v3 decodes these as Go's `time.Time`: a four-digit year, then
/// Go's layouts `2006-1-2`, `2006-1-2 15:4:5.999999999` and
/// `2006-1-2T15:4:5.999999999Z07:00` (either case of T), dates checked.
#[test]
fn timestamps() {
    for source in [
        "2001-12-14",
        "2001-1-2",
        "2000-02-29",
        "2001-12-14 21:59:43",
        "2001-12-14 21:59:43.10",
        "2001-12-14 1:2:3",
        "2001-12-14T21:59:43Z",
        "2001-12-14t21:59:43.123456789Z",
        "2001-12-14 21:59:43.1234567890",
        "2001-12-14T21:59:43+01:00",
        "2001-12-14T21:59:43-05:30",
        "2001-12-14T1:2:3Z",
        "2001-12-14T21:59:43.5+01:00",
        "0001-01-01",
        "2001-1-02",
        "9999-12-31T23:59:59Z",
        "2001-04-30",
        "2001-02-28",
        // Go: a comma before the fraction, a run of spaces for the
        // layout's one, and a zone up to +24:00 and :60.
        "2001-12-14 21:59:43,5",
        "2001-12-14T21:59:43,5Z",
        "2001-12-14  21:59:43",
        "2001-12-14T21:59:43+24:00",
        "2001-12-14T21:59:43+01:60",
    ] {
        assert_eq!(ok(source), Value::Timestamp(source.to_string()), "{source}");
    }
    for source in [
        "2001-13-01",
        "2001-02-30",
        "1900-02-29",
        "2001-12-14T21:59:43",
        "2001-12-14T25:00:00Z",
        "2001-12-14 21:60:00",
        "2001-12-14 21:59:60",
        "2001-12-14T21:59:43+0100",
        "2001-12-14 21:59:43.10 -5",
        "2001-012-14",
        "201-01-01",
        "2001-12-",
        "2001-12-14x",
        "2001-12-14 21:59:43.",
        "2001-12-14 21:59:43.5Z",
        "2001-12-14 21:59",
        "+2001-01-01",
        "2001-12-14T24:00:00Z",
        "2001-04-31",
        "2001-ab-01",
        "2001-01-ab",
        "2001x01-01",
        "2001-12-14T21:59:43+25:00",
        "2001-12-14T21:59:43+23:61",
    ] {
        assert!(!matches!(ok(source), Value::Timestamp(_)), "{source}");
    }
}

/// Quoted, literal and folded scalars are strings unless tagged.
#[test]
fn styled_scalars_are_strings() {
    assert_eq!(ok("'017'"), s("017"));
    assert_eq!(ok("\"true\""), s("true"));
    assert_eq!(ok("|\n  12\n"), s("12\n"));
    assert_eq!(ok(">-\n  null\n"), s("null"));
}

#[test]
fn tags() {
    assert_eq!(ok("!!str 017"), s("017"));
    assert_eq!(ok("!!int 017"), Value::Int(15));
    assert_eq!(ok("!!int \"5\""), Value::Int(5));
    assert_eq!(ok("!!float 017"), Value::Float(15.0));
    assert_eq!(ok("!!null ''"), Value::Null);
    assert_eq!(
        ok("!!timestamp 2001-01-01"),
        Value::Timestamp("2001-01-01".into())
    );
    // Tags yaml.v3 doesn't resolve leave the text a string.
    assert_eq!(ok("!vault abc"), s("abc"));
    assert_eq!(ok("! 12"), Value::Int(12));
    assert_eq!(ok("! '12'"), s("12"));
    assert_eq!(ok("!!seq x"), s("x"));
    assert_eq!(
        value("!!int abc"),
        Err("cannot decode !!str `abc` as a !!int".into())
    );
    assert_eq!(
        value("!!bool yes"),
        Err("cannot decode !!str `yes` as a !!bool".into())
    );
    assert_eq!(
        value("!!int 1.5"),
        Err("cannot decode !!float `1.5` as a !!int".into())
    );
    // `!!float` takes an i64 (yaml.v3's int and int64), not a uint64.
    assert_eq!(
        ok("!!float -9223372036854775808"),
        Value::Float(-9_223_372_036_854_775_808.0)
    );
    assert_eq!(
        value("!!float 9223372036854775808"),
        Err("cannot decode !!int `9223372036854775808` as a !!float".into())
    );
    assert_eq!(ok("!!float .5_5"), Value::Float(0.55));
    assert_eq!(
        value("!!int true"),
        Err("cannot decode !!bool `true` as a !!int".into())
    );
    // A verbatim core tag is the same tag.
    assert_eq!(ok("!<tag:yaml.org,2002:int> 7"), Value::Int(7));
    assert_eq!(ok("!<tag:yaml.org,2002:str> 7"), s("7"));
}

/// YAML 1.1's implicit types, as Ansible's loader resolves a plain
/// scalar: none is a string; the rest are.
#[test]
fn plain_scalars_yaml_1_1_types_are_not_strings() {
    for value in [
        "yes",
        "No",
        "ON",
        "off",
        "TRUE",
        "~",
        "null",
        "NULL",
        "",
        "0755",
        "0b101",
        "0x1F",
        "1_000",
        "-12",
        "+3",
        "1:20",
        "1:20.5",
        "1.5",
        "1.",
        ".5",
        "-.inf",
        ".NaN",
        "1.0e+3",
        "2027-01-02",
        "2027-1-2 3:04:05",
        "2027-01-02T03:04:05.5Z",
        "2027-01-02 03:04:05 +01:00",
        "<<",
        "=",
    ] {
        assert!(!is_yaml11_string(value), "{value:?} is a string to sb");
    }
    for value in [
        "sonarr",
        "sonarr-4k",
        "y",
        "n",
        "1e3",
        "0o17",
        "1.0e3",
        "08",
        "2027-01-02x",
        "nulls",
        "Yes!",
        "/opt",
        "1:60",
        "a b",
    ] {
        assert!(is_yaml11_string(value), "{value:?} isn't a string to sb");
    }
}
