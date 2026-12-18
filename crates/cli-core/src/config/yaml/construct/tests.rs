use super::*;

/// Whether the scalar `text` tagged with the core-schema `!!name` is
/// refused.
fn refuses(name: &str, text: &str) -> bool {
    matches!(
        scalar(Some(&format!("{CORE}{name}")), false, text, false),
        Scalar::Refused(_, Refused::TagMismatch)
    )
}

/// What Ansible's loader makes of `text` as a plain untagged value.
fn plain(text: &str) -> Scalar {
    scalar(None, true, text, false)
}

/// What ansible-core 2.22.0's `AnsibleLoader` refuses (`ValueError`,
/// `KeyError`, `AttributeError`, `binascii.Error` or a
/// `ConstructorError`), each a tag's constructor on a scalar.
#[test]
fn a_scalar_its_tag_does_not_fit_is_refused() {
    for (name, text) in [
        ("int", "abc"),
        ("int", "08"),
        ("int", ""),
        ("int", "0x"),
        ("int", "-"),
        ("int", "1:x"),
        ("float", "x"),
        ("float", ""),
        ("float", "1:x"),
        ("bool", "maybe"),
        ("bool", ""),
        ("bool", "y"),
        ("timestamp", "x"),
        ("timestamp", "2027-02-30"),
        ("timestamp", "2027-04-31"),
        ("timestamp", "2027-02-29"),
        ("timestamp", "1900-02-29"),
        ("timestamp", "2027-13-01"),
        ("timestamp", "0000-01-01"),
        ("timestamp", "2027-01-01 24:00:00"),
        ("timestamp", "2027-01-01 23:60:00"),
        ("timestamp", "2027-01-01 23:00:60"),
        ("timestamp", "2027-01-01 23:00"),
        ("timestamp", "2027-01-01T01:02:03+24"),
        ("timestamp", "2027-01-01T01:02:03+23:60"),
        ("binary", "a"),
        ("binary", "aGk"),
        ("binary", "aG=k"),
        ("binary", "=aGk"),
        ("binary", "aG="),
        ("binary", "aG\u{e9}="),
    ] {
        assert!(refuses(name, text), "!!{name} {text:?}");
    }
    // A known difference: Python's `int()` takes any Unicode decimal
    // digit (Ansible reads `!!int "٣"` as 3); sb takes ASCII digits.
    assert!(refuses("int", "\u{663}"));
    assert!(refuses("float", "\u{663}"));
}

/// What the same loader takes, with the value it gives in a comment
/// where it isn't plain.
#[test]
fn a_scalar_its_tag_fits_is_taken() {
    for (name, text) in [
        ("int", "0"),
        ("int", "-0"),
        ("int", "0o17"), // 15
        ("int", " 5 "),  // 5
        ("int", "1:30"), // 90
        ("int", "-0b101"),
        ("int", "0b0b1"), // 1: Python's `int("0b1", 2)`
        ("int", "--5"),   // -(-5)
        ("int", "1_000"),
        ("int", "0x_1F"),
        ("int", "0x0X1f"), // 31: Python's `int("0X1f", 16)`
        ("int", "017"),    // 15
        ("float", "1e3"),
        ("float", "inf"),
        ("float", "-.INF"),
        ("float", ".NaN"),
        ("float", "1_0.5"),
        ("float", "1:30.5"),
        ("float", " 2 "),
        ("bool", "YeS"),
        ("bool", "off"),
        ("null", "x"),
        ("str", "5"),
        ("str", ""),
        ("python/unicode", "x"),
        ("timestamp", "2028-02-29"),
        ("timestamp", "2027-02-28"),
        ("timestamp", "2027-04-30"),
        ("timestamp", "2000-02-29"),
        ("timestamp", "2027-1-2 3:04:05"),
        ("timestamp", "2027-01-01 23:59:59.5 -05:30"),
        ("timestamp", "2027-01-01T01:02:03Z"),
        ("timestamp", "2027-01-01T01:02:03+23:59"),
        ("timestamp", "2027-01-01\n"),
        ("binary", "aGk="),
        ("binary", "ab+/"),
        ("binary", "aGk=x"), // "hi1"
        ("binary", "@@@"),   // b""
        ("binary", ""),
        ("binary", "aG=k="),  // "hi"
        ("binary", "aG=\n="), // "h"
        ("binary", "aG==aG=="),
    ] {
        assert!(!refuses(name, text), "!!{name} {text:?}");
    }
}

/// A core-schema tag on the wrong kind of node is the constructor's
/// error, and `!vault` on a collection; a tag outside the core schema
/// isn't judged here.
#[test]
fn a_tag_on_the_wrong_kind_of_node_is_refused() {
    let core = |name: &str| format!("{CORE}{name}");
    assert_eq!(
        collection(&core("str"), Kind::Sequence).as_deref(),
        Some("a sequence tagged `!!str`, which Ansible's YAML loader reads only on a scalar")
    );
    assert_eq!(
        scalar(Some(&core("int")), false, "x", false),
        Scalar::Refused(
            "a value that doesn't fit its tag `!!int` (Ansible's YAML loader refuses it)"
                .to_string(),
            Refused::TagMismatch
        )
    );
    for (name, kind) in [
        ("omap", Kind::Mapping),
        ("python/dict", Kind::Sequence),
        ("int", Kind::Sequence),
        ("null", Kind::Mapping),
    ] {
        assert!(collection(&core(name), kind).is_some(), "!!{name}");
    }
    for name in ["seq", "pairs", "map", "set"] {
        assert!(
            matches!(
                scalar(Some(&core(name)), true, "x", false),
                Scalar::Refused(_, Refused::TagMismatch)
            ),
            "!!{name}"
        );
    }
    for (name, kind) in [
        ("seq", Kind::Sequence),
        ("omap", Kind::Sequence),
        ("pairs", Kind::Sequence),
        ("map", Kind::Mapping),
        ("python/dict", Kind::Mapping),
        ("set", Kind::Mapping),
    ] {
        assert_eq!(collection(&core(name), kind), None, "!!{name}");
    }
    assert_eq!(collection("!unsafe", Kind::Sequence), None);
    assert_eq!(
        collection("!vault", Kind::Mapping).as_deref(),
        Some("a mapping tagged `!vault`, which Ansible's YAML loader reads only on a scalar")
    );
    assert!(collection("!vault-encrypted", Kind::Sequence).is_some());
    assert_eq!(scalar(Some("!vault"), true, "x", false), Scalar::Taken);
    assert_eq!(collection("!example", Kind::Sequence), None);
    assert_eq!(scalar(Some("!example"), true, "=", false), Scalar::Taken);
}

/// `PyYAML`'s implicit resolvers, in their order: each type's forms,
/// and texts that look like one but are strings (ansible-core
/// 2.22.0's `AnsibleLoader`).
#[test]
fn yaml_1_1_resolves_a_plain_text_to_its_type() {
    for (text, expected) in [
        ("yes", Some(Implicit::Bool)),
        ("OFF", Some(Implicit::Bool)),
        ("1.5", Some(Implicit::Float)),
        ("1:30.5", Some(Implicit::Float)),
        (".inf", Some(Implicit::Float)),
        ("1._", Some(Implicit::Float)),
        ("0755", Some(Implicit::Int)),
        ("0b_", Some(Implicit::Int)),
        ("0x_", Some(Implicit::Int)),
        ("1:30", Some(Implicit::Int)),
        ("<<", Some(Implicit::Merge)),
        ("~", Some(Implicit::Null)),
        ("", Some(Implicit::Null)),
        ("2027-02-30", Some(Implicit::Timestamp)),
        ("2027-1-1 1:02:03", Some(Implicit::Timestamp)),
        ("=", Some(Implicit::Value)),
        ("=\n", Some(Implicit::Value)),
        ("5\n", Some(Implicit::Int)),
        ("y", None),
        ("1e3", None),
        ("0o17", None),
        ("08", None),
        ("2027-1-1", None),
        ("1:60", None),
        ("==", None),
        ("<<<", None),
        ("=\n\n", None),
        // PyYAML picks resolvers by the first character: a lone line
        // break has none, though `$` would let null's empty match.
        ("\n", None),
        ("\n\n", None),
        (" \n", None),
        ("x", None),
    ] {
        assert_eq!(yaml11_implicit(text), expected, "{text:?}");
    }
}

/// A plain value whose YAML 1.1 type's constructor refuses it is
/// refused (an impossible date, `0b_`); `=` and `<<` have none, but a
/// key of a flattened mapping reads them as text and a merge key.
#[test]
fn a_plain_value_is_constructed_as_its_yaml_1_1_type() {
    for text in [
        "2027-02-30",
        "2027-02-29",
        "2027-04-31",
        "2027-13-01",
        "0000-01-01",
        "2027-01-01 24:00:00",
        "2027-01-01 23:60:00",
        "2027-01-01 23:59:60",
        "2027-01-01T01:02:03+24",
        "2027-01-01T01:02:03+23:60",
        "2027-2-30 1:02:03",
        "0b_",
        "0x_",
        "-0b_",
        "+0x__",
    ] {
        assert!(
            matches!(plain(text), Scalar::Refused(_, Refused::TagMismatch)),
            "{text}"
        );
    }
    for text in [
        "2028-02-29",
        "2027-01-01",
        "2027-01-01T01:02:03+23:59",
        "2027-01-01 01:02:03.5 Z",
        "2027-1-1",
        "2027-1-1 1:02:03",
        "0_",
        "0b1_",
        "1._",
        "1_.e+5",
        "0:0.",
        "08",
        "yes",
        "",
        "=x",
    ] {
        assert_eq!(plain(text), Scalar::Taken, "{text}");
    }
    assert_eq!(
        plain("2027-02-30"),
        Scalar::Refused(
            "a value YAML 1.1 reads as `!!timestamp` that doesn't fit it (Ansible's YAML \
             loader refuses it; quote it, untagged or tagged `!!str`, to keep it text)"
                .to_string(),
            Refused::TagMismatch
        )
    );
    assert_eq!(
        plain("="),
        Scalar::Refused(
            "a `=` value is YAML 1.1's value tag, which Ansible's YAML loader has no \
             constructor for (quote it, untagged or tagged `!!str`)"
                .to_string(),
            Refused::Syntax
        )
    );
    assert!(matches!(plain("<<"), Scalar::Refused(_, Refused::Syntax)));
    assert_eq!(scalar(None, true, "<<", true), Scalar::MergeKey);
    assert_eq!(scalar(None, true, "=", true), Scalar::Taken);
    // Quoted and untagged: a string, whatever it holds.
    for text in ["=", "<<", "2027-02-30", "0b_"] {
        assert_eq!(scalar(None, false, text, false), Scalar::Taken, "{text}");
    }
}

/// `!` resolves its scalar as YAML 1.1 does in any style, as a key
/// too; `!unsafe` and `!vault` resolve it again in any style, as a
/// key too, where `=` and `<<` are still refused; `!vault` then
/// needs a string.
#[test]
fn a_resolving_tag_resolves_its_text_in_any_style() {
    for tag in ["!", "!unsafe", "!vault", "!vault-encrypted"] {
        for (text, kind) in [
            ("=", Refused::Syntax),
            ("<<", Refused::Syntax),
            ("=\n", Refused::Syntax),
            ("2027-02-30", Refused::TagMismatch),
            ("0b_", Refused::TagMismatch),
        ] {
            assert!(
                matches!(scalar(Some(tag), false, text, false), Scalar::Refused(_, k) if k == kind),
                "{tag} {text:?}"
            );
        }
    }
    assert_eq!(scalar(Some("!"), false, "<<", true), Scalar::MergeKey);
    assert_eq!(scalar(Some("!"), false, "=", true), Scalar::Taken);
    for tag in ["!unsafe", "!vault"] {
        for text in ["=", "<<"] {
            assert!(
                matches!(scalar(Some(tag), true, text, true), Scalar::Refused(..)),
                "{tag} {text}"
            );
        }
    }
    for text in ["5", "yes", "2027-01-01", "", "~", "1.5", "5\n"] {
        assert_eq!(
            scalar(Some("!unsafe"), false, text, false),
            Scalar::Taken,
            "{text}"
        );
        assert_eq!(
            scalar(Some("!"), false, text, false),
            Scalar::Taken,
            "{text}"
        );
        assert!(
            matches!(
                scalar(Some("!vault"), false, text, false),
                Scalar::Refused(_, Refused::TagMismatch)
            ),
            "!vault {text:?}"
        );
    }
    assert_eq!(
        scalar(Some("!vault"), true, "5", false),
        Scalar::Refused(
            "a `!vault` value YAML 1.1 reads as `!!int`, not a string (Ansible's YAML \
             loader refuses it)"
                .to_string(),
            Refused::TagMismatch
        )
    );
    // `!vault "\n"` and a `|+` block of blank lines: strings.
    for text in [
        "x",
        "x\n",
        "=x",
        "$ANSIBLE_VAULT;1.1;AES256\n6162\n",
        "\n",
        "\n\n",
        " \n",
    ] {
        assert_eq!(
            scalar(Some("!vault"), false, text, false),
            Scalar::Taken,
            "{text:?}"
        );
    }
}

/// Reference `PyYAML` 6.0.3 implicit resolver using the upstream regexes.
fn ref_yaml11_implicit(text: &str) -> Option<Implicit> {
    static RESOLVERS: std::sync::LazyLock<[(Implicit, regex::Regex); 7]> = std::sync::LazyLock::new(
        || {
            let resolver = |implicit, pattern: &str| {
                let anchored = format!("^(?:{pattern})$");
                (
                    implicit,
                    regex::Regex::new(&anchored).expect("PyYAML regex compiles"),
                )
            };
            [
                resolver(
                    Implicit::Bool,
                    r"yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF",
                ),
                resolver(
                    Implicit::Float,
                    r"[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN)",
                ),
                resolver(
                    Implicit::Int,
                    r"[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+",
                ),
                resolver(Implicit::Merge, r"<<"),
                resolver(Implicit::Null, r"~|null|Null|NULL|"),
                resolver(
                    Implicit::Timestamp,
                    r"[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?(?:[Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?",
                ),
                resolver(Implicit::Value, r"="),
            ]
        },
    );
    let line = text.strip_suffix('\n').filter(|line| !line.is_empty());
    RESOLVERS.iter().find_map(|(implicit, pattern)| {
        let matched = pattern.is_match(text) || line.is_some_and(|line| pattern.is_match(line));
        matched.then_some(*implicit)
    })
}

fn ref_constructs_timestamp(text: &str) -> bool {
    static TIMESTAMP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:[Tt]|[ \t]+)([0-9]{1,2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+]([0-9]{1,2})(?::([0-9]{2}))?))?)?$",
        )
        .expect("PyYAML timestamp regex compiles")
    });
    let text = text.strip_suffix('\n').unwrap_or(text);
    let Some(parts) = TIMESTAMP.captures(text) else {
        return false;
    };
    let number = |index: usize| {
        parts
            .get(index)
            .map(|part| part.as_str().parse::<i16>().unwrap_or_default())
    };
    let small = |value: i16| i8::try_from(value).unwrap_or(i8::MAX);
    let (Some(year), Some(month), Some(day)) = (number(1), number(2), number(3)) else {
        return false;
    };
    if year == 0 || jiff::civil::Date::new(year, small(month), small(day)).is_err() {
        return false;
    }
    let time = number(4).is_none_or(|hour| {
        let minute = number(5).unwrap_or_default();
        let second = number(6).unwrap_or_default();
        jiff::civil::Time::new(small(hour), small(minute), small(second), 0).is_ok()
    });
    let offset = number(7).is_none_or(|hours| hours * 60 + number(8).unwrap_or(0) < 24 * 60);
    time && offset
}

proptest::proptest! {
    #[test]
    fn yaml11_implicit_matches_pyyaml_regexes(
        s in "[0-9a-fA-FxX_.eE:+\\-~<=TtZz \t\n]{0,32}"
    ) {
        proptest::prop_assert_eq!(yaml11_implicit(&s), ref_yaml11_implicit(&s), "input: {:?}", s);
        proptest::prop_assert_eq!(constructs_timestamp(&s), ref_constructs_timestamp(&s), "input: {:?}", s);
    }

    #[test]
    fn yaml11_implicit_matches_special_scalars(
        prefix in proptest::sample::select(vec!["", "+", "-", "."]),
        word in proptest::sample::select(vec![
            "yes", "Yes", "YES", "no", "No", "NO", "true", "True", "TRUE",
            "false", "False", "FALSE", "on", "On", "ON", "off", "Off", "OFF",
            "null", "Null", "NULL", "inf", "Inf", "INF", "nan", "NaN", "NAN",
            ".inf", ".Inf", ".INF", ".nan", ".NaN", ".NAN",
            "0b01_0", "0x1A_f", "0755", "08", "1:23", "1:23.4", "1:60.0", "1:23:45",
            "1.5e+2", "1.5E-2", "1.5e2", ".5e+1", ".5e1", ".5e+",
        ]),
        suffix in proptest::sample::select(vec!["", "\n", "\n\n", "x", ":0"]),
    ) {
        let s = format!("{prefix}{word}{suffix}");
        proptest::prop_assert_eq!(yaml11_implicit(&s), ref_yaml11_implicit(&s), "input: {:?}", s);
        proptest::prop_assert_eq!(constructs_timestamp(&s), ref_constructs_timestamp(&s), "input: {:?}", s);
    }

    #[test]
    fn yaml11_implicit_matches_generated_timestamps(
        y in 0_u16..10000,
        m in 0_u8..15,
        d in 0_u8..35,
        sep in proptest::sample::select(vec!["", "T", "t", " ", "  \t"]),
        h in 0_u8..26,
        min in 0_u8..62,
        sec in 0_u8..62,
        frac in proptest::sample::select(vec!["", ".", ".0", ".123456"]),
        tz in proptest::sample::select(vec!["", "Z", " Z", " ", "+0", "-5", "+02:30", " -24:00", "+23:59", "+99:00"]),
        nl in proptest::bool::ANY,
    ) {
        let mut s = if sep.is_empty() {
            format!("{y:04}-{m}-{d}")
        } else {
            format!("{y:04}-{m}-{d}{sep}{h}:{min:02}:{sec:02}{frac}{tz}")
        };
        if nl {
            s.push('\n');
        }
        proptest::prop_assert_eq!(yaml11_implicit(&s), ref_yaml11_implicit(&s), "input: {:?}", s);
        proptest::prop_assert_eq!(constructs_timestamp(&s), ref_constructs_timestamp(&s), "input: {:?}", s);
    }
}

#[test]
fn yaml11_implicit_edges_match_pyyaml_regexes() {
    for s in [
        "10.5",
        "1_0.5",
        "1.0e+",
        "1.0e-",
        "10:59",
        "10:59.5",
        "0b",
        "0x",
        "0b1",
        "0x1",
        "2027-01-01T00:00:00Z",
        "2027-01-01T00:00:00Zx",
    ] {
        assert_eq!(yaml11_implicit(s), ref_yaml11_implicit(s), "input: {s:?}");
        assert_eq!(
            constructs_timestamp(s),
            ref_constructs_timestamp(s),
            "input: {s:?}"
        );
    }
}
