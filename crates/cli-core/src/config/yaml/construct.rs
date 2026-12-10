//! What Ansible's constructor makes of the nodes its loader parsed, as
//! `PyYAML` 6.0.3's `SafeConstructor` and ansible-core 2.22.0's
//! constructor build them
//! (<https://github.com/yaml/pyyaml/blob/6.0.3/lib/yaml/constructor.py>,
//! `ansible/_internal/_yaml/_constructor.py`), checked with
//! ansible-core 2.22.0's `AnsibleLoader` on libyaml: how a scalar's tag is
//! resolved (YAML 1.1's implicit types, [`yaml11_implicit`]), whether the
//! constructor of a scalar's tag, written or implicit, takes its text
//! ([`scalar`]), and whether a collection's tag takes it
//! ([`collection`]). The merge key's and `!!omap`'s rules on their
//! nodes are the stream's (`stream_of`).
//!
//! Why our own: no Rust crate constructs as `PyYAML` does. saphyr and
//! yaml.v3 (sb-config's `scalar::resolve`) read YAML 1.2's core schema,
//! where `!!int 1:30` and `!!bool yes` don't fit and `!!null x` doesn't
//! either; serde-saphyr 2.0.0's tag checks are its own set, and its YAML
//! 1.1 booleans take `y`, `n` and any case, which `PyYAML` reads as
//! strings.

use std::sync::LazyLock;

use super::Refused;

/// The core schema's tag prefix, as saphyr-parser resolves `!!`.
pub(super) const CORE: &str = "tag:yaml.org,2002:";

/// `PyYAML` 6.0.3's implicit resolvers, the ones Ansible's loader uses
/// (<https://github.com/yaml/pyyaml/blob/6.0.3/lib/yaml/resolver.py>):
/// bool, float, int, merge, null, timestamp and value, in that file's
/// order, written out of its verbose mode; the first that matches gives
/// the tag. Each resolver is tried only on the first characters it lists
/// (`resolve` picks them by `value[0]`, or `''` for an empty text): its
/// own pattern implies them, but for null's empty match, which Python's
/// `$` would also give a lone line break; [`yaml11_implicit`] keeps that
/// one a string. The eighth, `yaml` (`!`, `&`, `*`), is left out: as its
/// own comment says, a plain scalar can't start with those. Why not
/// saphyr's resolver: it is YAML 1.2's core schema (no `yes`, `0755`, `_`,
/// sexagesimals or timestamps).
static RESOLVERS: LazyLock<[(Implicit, regex::Regex); 7]> = LazyLock::new(|| {
    let resolver = |implicit, pattern: &str| {
        let anchored = format!("^(?:{pattern})$");
        (
            implicit,
            regex::Regex::new(&anchored).expect("PyYAML's implicit resolvers compile"),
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
});

/// A core-schema type YAML 1.1 resolves a plain scalar to: `PyYAML`'s
/// implicit resolvers' tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Implicit {
    /// `tag:yaml.org,2002:bool`.
    Bool,
    /// `tag:yaml.org,2002:float`.
    Float,
    /// `tag:yaml.org,2002:int`.
    Int,
    /// `tag:yaml.org,2002:merge`, which Ansible's loader has no
    /// constructor for but as a mapping's key.
    Merge,
    /// `tag:yaml.org,2002:null`.
    Null,
    /// `tag:yaml.org,2002:timestamp`.
    Timestamp,
    /// `tag:yaml.org,2002:value`, which Ansible's loader has no
    /// constructor for but as a mapping's key.
    Value,
}

impl Implicit {
    /// The tag's name after the core-schema prefix (`int`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Implicit::Bool => "bool",
            Implicit::Float => "float",
            Implicit::Int => "int",
            Implicit::Merge => "merge",
            Implicit::Null => "null",
            Implicit::Timestamp => "timestamp",
            Implicit::Value => "value",
        }
    }
}

/// The core-schema type YAML 1.1 resolves `text` to as a plain scalar,
/// as Ansible's loader resolves it, or `None` for a string. Python's `$`
/// also matches before a final line break, so a text ending in one (a
/// block scalar that `!unsafe` resolves again) resolves as without it,
/// unless nothing is left: `resolve` picks resolvers by the first
/// character, and a line break has none, so a lone one is a string.
#[must_use]
pub fn yaml11_implicit(text: &str) -> Option<Implicit> {
    let line = text.strip_suffix('\n').filter(|line| !line.is_empty());
    RESOLVERS.iter().find_map(|(implicit, pattern)| {
        let matched = pattern.is_match(text) || line.is_some_and(|line| pattern.is_match(line));
        matched.then_some(*implicit)
    })
}

/// A node's kind, as a constructor checks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Scalar,
    Sequence,
    Mapping,
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Kind::Scalar => "a scalar",
            Kind::Sequence => "a sequence",
            Kind::Mapping => "a mapping",
        }
    }
}

/// What Ansible's loader makes of a scalar.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Scalar {
    /// It constructs it.
    Taken,
    /// A merge key (`<<`) of a mapping it flattens: its value must be a
    /// mapping or a list of them.
    MergeKey,
    /// It refuses it, why, and the kind of refusal.
    Refused(String, Refused),
}

/// What Ansible's loader makes of a scalar `text`, `plain` or not, tagged
/// `tag` (resolved, `None` for none); `flattened_key` when it is a key of
/// a mapping `construct_mapping` builds (not an `!!omap` item), whose
/// `flatten_mapping` reads a `<<` key as a merge key and a `=` key as
/// text. A plain untagged scalar, and one tagged `!` in any style, is
/// resolved as YAML 1.1 resolves it ([`yaml11_implicit`]); one tagged
/// `!unsafe` or `!vault` too, in any style, and as a key too (ansible-core's
/// `_resolve_and_construct_object`), and `!vault` then needs a string.
/// The resolved type's constructor must take the text: `value` and
/// `merge` have none. A core-schema tag's constructor must take it
/// ([`scalar_fits`]). Any other tag is the caller's (`constructed`).
/// The message never quotes the value, which may be a secret.
pub(super) fn scalar(tag: Option<&str>, plain: bool, text: &str, flattened_key: bool) -> Scalar {
    let (keys_read, vault) = match tag {
        None if plain => (true, None),
        None => return Scalar::Taken,
        Some("!") => (true, None),
        Some("!unsafe") => (false, None),
        Some(vault @ ("!vault" | "!vault-encrypted")) => (false, Some(vault)),
        Some(tag) => {
            return match tag.strip_prefix(CORE) {
                Some(name) if wanted(name) == Some(Kind::Scalar) && !scalar_fits(name, text) => {
                    Scalar::Refused(
                        format!(
                            "a value that doesn't fit its tag `!!{name}` (Ansible's YAML loader \
                             refuses it)"
                        ),
                        Refused::TagMismatch,
                    )
                }
                Some(name) => collection_tag(name, Kind::Scalar).map_or(Scalar::Taken, |problem| {
                    Scalar::Refused(problem, Refused::TagMismatch)
                }),
                None => Scalar::Taken,
            };
        }
    };
    match yaml11_implicit(text) {
        Some(Implicit::Merge) if keys_read && flattened_key => Scalar::MergeKey,
        Some(Implicit::Value) if keys_read && flattened_key => Scalar::Taken,
        Some(implicit @ (Implicit::Merge | Implicit::Value)) => {
            let written = if implicit == Implicit::Merge {
                "<<"
            } else {
                "="
            };
            let name = implicit.name();
            Scalar::Refused(
                format!(
                    "a `{written}` value is YAML 1.1's {name} tag, which Ansible's YAML loader \
                     has no constructor for (quote it, untagged or tagged `!!str`)"
                ),
                Refused::Syntax,
            )
        }
        Some(implicit) if !scalar_fits(implicit.name(), text) => Scalar::Refused(
            format!(
                "a value YAML 1.1 reads as `!!{}` that doesn't fit it (Ansible's YAML loader \
                 refuses it; quote it, untagged or tagged `!!str`, to keep it text)",
                implicit.name()
            ),
            Refused::TagMismatch,
        ),
        Some(implicit) => vault.map_or(Scalar::Taken, |vault| {
            Scalar::Refused(
                format!(
                    "a `{vault}` value YAML 1.1 reads as `!!{}`, not a string (Ansible's YAML \
                     loader refuses it)",
                    implicit.name()
                ),
                Refused::TagMismatch,
            )
        }),
        None => Scalar::Taken,
    }
}

/// The kind of node the core-schema tag `name` (`int`) wants, for each
/// tag `SafeConstructor` and ansible-core's constructor construct; `None`
/// for one they don't.
fn wanted(name: &str) -> Option<Kind> {
    match name {
        "binary" | "bool" | "float" | "int" | "null" | "python/unicode" | "str" | "timestamp" => {
            Some(Kind::Scalar)
        }
        "omap" | "pairs" | "seq" => Some(Kind::Sequence),
        "map" | "python/dict" | "set" => Some(Kind::Mapping),
        _ => None,
    }
}

/// Why the core-schema tag `name` refuses a node of `kind`, if it does.
fn collection_tag(name: &str, kind: Kind) -> Option<String> {
    let wanted = wanted(name)?;
    (wanted != kind).then(|| {
        format!(
            "{} tagged `!!{name}`, which Ansible's YAML loader reads only on {}",
            kind.name(),
            wanted.name()
        )
    })
}

/// Why the constructor of `tag` (resolved) refuses a collection of
/// `kind`, if it does: a core-schema tag of another kind of node, or
/// `!vault`, which needs a string (ansible-core's `_constructor.py`:
/// "the '!vault' tag requires a string value"). The tag is named in
/// short form (`!!str`).
pub(super) fn collection(tag: &str, kind: Kind) -> Option<String> {
    if matches!(tag, "!vault" | "!vault-encrypted") {
        return Some(format!(
            "{} tagged `{tag}`, which Ansible's YAML loader reads only on a scalar",
            kind.name()
        ));
    }
    collection_tag(tag.strip_prefix(CORE)?, kind)
}

/// Whether the constructor of the core-schema scalar tag `name` (`int`)
/// takes `text`: `construct_yaml_bool`, `_int`, `_float`, `_timestamp`
/// and `_binary`; `!!str`, `!!null` and `!!python/unicode` take any text.
/// Python's `int()` and `float()` also take other Unicode decimal digits
/// (`!!int "٣"`, `!!float "٣"`), which this refuses: a kept difference.
fn scalar_fits(name: &str, text: &str) -> bool {
    match name {
        "bool" => matches!(
            text.to_lowercase().as_str(),
            "yes" | "no" | "true" | "false" | "on" | "off"
        ),
        "int" => constructs_int(text),
        "float" => constructs_float(text),
        "timestamp" => constructs_timestamp(text),
        "binary" => constructs_binary(text),
        _ => true,
    }
}

/// `text` with one leading sign taken off, as `PyYAML`'s int and float
/// constructors do (an empty text, where their `value[0]` fails, is left
/// empty, which no Python `int()` or `float()` reads either).
fn unsigned(text: &str) -> &str {
    text.strip_prefix(['-', '+']).unwrap_or(text)
}

/// `construct_yaml_int`: underscores dropped, one sign, then `0`, `0b`,
/// `0x`, a leading `0` (octal), sexagesimal parts, or decimal, each read
/// by Python's `int()`.
fn constructs_int(text: &str) -> bool {
    let plain = text.replace('_', "");
    let value = unsigned(&plain);
    if value == "0" {
        true
    } else if let Some(digits) = value.strip_prefix("0b") {
        python_int(digits, 2)
    } else if let Some(digits) = value.strip_prefix("0x") {
        python_int(digits, 16)
    } else if value.starts_with('0') {
        python_int(value, 8)
    } else if value.contains(':') {
        value.split(':').all(|part| python_int(part, 10))
    } else {
        python_int(value, 10)
    }
}

/// Python's `int(text, base)`: white space around, a sign, the base's
/// own prefix for 2, 8 and 16, then at least one digit of the base.
fn python_int(text: &str, base: u32) -> bool {
    let text = text.trim();
    let text = text.strip_prefix(['-', '+']).unwrap_or(text);
    let prefix = match base {
        2 => Some(["0b", "0B"]),
        8 => Some(["0o", "0O"]),
        16 => Some(["0x", "0X"]),
        _ => None,
    };
    let digits = prefix
        .and_then(|both| both.iter().find_map(|p| text.strip_prefix(p)))
        .unwrap_or(text);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii() && c.is_digit(base))
}

/// `construct_yaml_float`: underscores dropped, lower case, one sign,
/// then `.inf`, `.nan`, sexagesimal parts, or what Python's `float()`
/// reads (Rust's `f64` parser takes the same forms: digits with an
/// optional point and exponent, `inf`, `infinity`, `nan`, signed).
fn constructs_float(text: &str) -> bool {
    let plain = text.replace('_', "").to_lowercase();
    let value = unsigned(&plain);
    // Without a `:` the one part is the value, as Python's `float()`
    // reads it.
    matches!(value, ".inf" | ".nan")
        || value
            .split(':')
            .all(|part| part.trim().parse::<f64>().is_ok())
}

/// `PyYAML`'s `timestamp_regexp`, as `construct_yaml_timestamp` matches
/// a value against it.
static TIMESTAMP: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:[Tt]|[ \t]+)([0-9]{1,2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+]([0-9]{1,2})(?::([0-9]{2}))?))?)?$",
    )
    .expect("PyYAML's timestamp pattern compiles")
});

/// `construct_yaml_timestamp`: the pattern matches (Python's `$` also
/// before a final line break), and Python's `date`, `datetime` and
/// `timezone` take the parts: a date that exists from year 1, a time
/// within the day, an offset under 24 hours. jiff checks the date and
/// the time
/// (<https://docs.rs/jiff/0.2.38/jiff/civil/struct.Date.html#method.new>,
/// <https://docs.rs/jiff/0.2.38/jiff/civil/struct.Time.html#method.new>:
/// no leap second). Why not jiff alone: its dates start at year -9999,
/// Python's at 1; and its `Offset` takes up to ±25:59:59
/// (<https://docs.rs/jiff/0.2.38/jiff/tz/struct.Offset.html#method.from_seconds>),
/// Python's `timezone` less than 24 hours; and the pattern is `PyYAML`'s.
fn constructs_timestamp(text: &str) -> bool {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let Some(parts) = TIMESTAMP.captures(text) else {
        return false;
    };
    // Every group is ASCII digits, at most four of them: each parses.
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

/// `construct_yaml_binary`: ASCII text Python's `base64.decodebytes`
/// decodes. Its non-strict `a2b_base64` skips characters outside the
/// alphabet and every `=`, and fails only when the data characters leave
/// one over a multiple of four, or leave two or three without as many
/// `=` after the last of them as the group lacks: `CPython` 3.14.10's
/// <https://github.com/python/cpython/blob/v3.14.10/Modules/binascii.c>,
/// the Python Saltbox pins (its `.python-version`, which sb's Ansible
/// venv is built with). Python 3.14.0 stopped at the first pad that
/// completes a group; this takes 3.14.10's rule. Why not base64 0.22.1
/// (already in sb): its decoder refuses a byte outside the alphabet
/// (`DecodeError::InvalidByte`), which `a2b_base64` skips, and its
/// `DecodePaddingMode` (indifferent, canonical or none) can't express
/// pads anywhere, skipped, but counted after the last data character.
fn constructs_binary(text: &str) -> bool {
    if !text.is_ascii() {
        return false;
    }
    let data = |c: char| c.is_ascii_alphanumeric() || c == '+' || c == '/';
    let count = text.chars().filter(|&c| data(c)).count();
    let padding = text
        .chars()
        .rev()
        .take_while(|&c| !data(c))
        .filter(|&c| c == '=')
        .count();
    match count % 4 {
        0 => true,
        1 => false,
        left => left + padding >= 4,
    }
}

#[cfg(test)]
mod tests {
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
}
