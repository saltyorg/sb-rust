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

use std::borrow::Cow;

use super::Refused;

/// The core schema's tag prefix, as saphyr-parser resolves `!!`.
pub(super) const CORE: &str = "tag:yaml.org,2002:";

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
/// as `PyYAML` 6.0.3's implicit resolvers resolve it
/// (<https://github.com/yaml/pyyaml/blob/6.0.3/lib/yaml/resolver.py>),
/// or `None` for a string. Dispatched by the first byte and matched by
/// hand rather than running `regex` on every plain scalar of every start
/// (why not `regex`: compiling and executing seven patterns per plain
/// scalar dominated inventory startup; the tests verify equivalence
/// against `PyYAML`'s exact regexes with `proptest`). Python's `$` also
/// matches before a final line break, so a text ending in one (a block
/// scalar that `!unsafe` resolves again) resolves as without it, unless
/// nothing is left: `resolve` picks resolvers by the first character,
/// and a line break has none, so a lone one is a string.
#[must_use]
pub fn yaml11_implicit(text: &str) -> Option<Implicit> {
    if text.is_empty() {
        return Some(Implicit::Null);
    }
    if text == "\n" {
        return None;
    }
    let s = text.strip_suffix('\n').unwrap_or(text);
    match s.as_bytes()[0] {
        b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' => match s {
            "yes" | "Yes" | "YES" | "no" | "No" | "NO" | "true" | "True" | "TRUE" | "false"
            | "False" | "FALSE" | "on" | "On" | "ON" | "off" | "Off" | "OFF" => {
                Some(Implicit::Bool)
            }
            "null" | "Null" | "NULL" => Some(Implicit::Null),
            _ => None,
        },
        b'~' => (s == "~").then_some(Implicit::Null),
        b'<' => (s == "<<").then_some(Implicit::Merge),
        b'=' => (s == "=").then_some(Implicit::Value),
        b'.' => is_dot_float(s).then_some(Implicit::Float),
        b'-' | b'+' => {
            let rest = &s[1..];
            if matches!(rest, ".inf" | ".Inf" | ".INF") || is_unsigned_float(rest) {
                Some(Implicit::Float)
            } else if is_unsigned_int(rest) {
                Some(Implicit::Int)
            } else {
                None
            }
        }
        b'0'..=b'9' => {
            if is_unsigned_float(s) {
                Some(Implicit::Float)
            } else if is_unsigned_int(s) {
                Some(Implicit::Int)
            } else if parse_timestamp(s, true).is_some() {
                Some(Implicit::Timestamp)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether `s` (starting with `.`) matches `PyYAML`'s `.`-leading float
/// branches: `\.(?:inf|Inf|INF|nan|NaN|NAN)` or
/// `\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?`.
fn is_dot_float(s: &str) -> bool {
    if matches!(s, ".inf" | ".Inf" | ".INF" | ".nan" | ".NaN" | ".NAN") {
        return true;
    }
    let b = s.as_bytes();
    if b.len() < 2 || !b[1].is_ascii_digit() {
        return false;
    }
    let mut i = 2;
    while b.get(i).is_some_and(|&c| c.is_ascii_digit() || c == b'_') {
        i += 1;
    }
    i == b.len() || matches_float_exponent(b, i)
}

/// Whether `s` (without leading sign) matches `PyYAML`'s digit-leading
/// float branches: `[0-9][0-9_]*\.[0-9_]*(?:[eE][-+][0-9]+)?` or
/// `[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*`.
fn is_unsigned_float(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() {
        return false;
    }
    let mut i = 1;
    while b.get(i).is_some_and(|&c| c.is_ascii_digit() || c == b'_') {
        i += 1;
    }
    match b.get(i) {
        Some(&b'.') => {
            i += 1;
            while b.get(i).is_some_and(|&c| c.is_ascii_digit() || c == b'_') {
                i += 1;
            }
            i == b.len() || matches_float_exponent(b, i)
        }
        Some(&b':') => {
            while b.get(i) == Some(&b':') {
                i += 1;
                let Some(next) = consume_sexagesimal_part(b, i) else {
                    return false;
                };
                i = next;
            }
            if b.get(i) != Some(&b'.') {
                return false;
            }
            i += 1;
            while b.get(i).is_some_and(|&c| c.is_ascii_digit() || c == b'_') {
                i += 1;
            }
            i == b.len()
        }
        _ => false,
    }
}

/// Whether `b[i..]` matches `PyYAML`'s float exponent `[eE][-+][0-9]+`.
fn matches_float_exponent(b: &[u8], mut i: usize) -> bool {
    if !matches!(b.get(i), Some(b'e' | b'E')) {
        return false;
    }
    i += 1;
    if !matches!(b.get(i), Some(b'-' | b'+')) {
        return false;
    }
    i += 1;
    let start = i;
    while b.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    i > start && i == b.len()
}

/// Consume `[0-5]?[0-9]` at `b[i..]`, returning the index after it.
fn consume_sexagesimal_part(b: &[u8], i: usize) -> Option<usize> {
    let first = *b.get(i)?;
    if !first.is_ascii_digit() {
        return None;
    }
    if matches!(first, b'0'..=b'5') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        Some(i + 2)
    } else {
        Some(i + 1)
    }
}

/// Whether `s` (without leading sign) matches `PyYAML`'s implicit int
/// branches: `0b[0-1_]+`, `0[0-7_]+`, `0|[1-9][0-9_]*`,
/// `0x[0-9a-fA-F_]+`, or `[1-9][0-9_]*(?::[0-5]?[0-9])+`.
fn is_unsigned_int(s: &str) -> bool {
    let b = s.as_bytes();
    let Some(&first) = b.first() else {
        return false;
    };
    if first == b'0' {
        return match b.get(1) {
            None => true,
            Some(b'b') => b.len() > 2 && b[2..].iter().all(|&c| matches!(c, b'0' | b'1' | b'_')),
            Some(b'x') => b.len() > 2 && b[2..].iter().all(|&c| c.is_ascii_hexdigit() || c == b'_'),
            Some(_) => b[1..].iter().all(|&c| matches!(c, b'0'..=b'7' | b'_')),
        };
    }
    if !matches!(first, b'1'..=b'9') {
        return false;
    }
    let mut i = 1;
    while b.get(i).is_some_and(|&c| c.is_ascii_digit() || c == b'_') {
        i += 1;
    }
    if i == b.len() {
        return true;
    }
    while b.get(i) == Some(&b':') {
        i += 1;
        let Some(next) = consume_sexagesimal_part(b, i) else {
            return false;
        };
        i = next;
    }
    i == b.len()
}

/// Parsed fields of `PyYAML`'s timestamp pattern.
struct TimestampParts {
    year: i16,
    month: i16,
    day: i16,
    time: Option<(i16, i16, i16)>,
    offset: Option<(i16, i16)>,
}

/// Read exact `n` ASCII digits (at most 4) into an `i16`.
fn read_exact_digits(b: &[u8], i: &mut usize, n: usize) -> Option<i16> {
    let slice = b.get(*i..*i + n)?;
    let mut val = 0_i16;
    for &c in slice {
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + i16::from(c - b'0');
    }
    *i += n;
    Some(val)
}

/// Read 1 or 2 ASCII digits into `(value, digit_count)`.
fn read_1_or_2_digits(b: &[u8], i: &mut usize) -> Option<(i16, usize)> {
    let first = *b.get(*i)?;
    if !first.is_ascii_digit() {
        return None;
    }
    *i += 1;
    let val = i16::from(first - b'0');
    if let Some(&second) = b.get(*i)
        && second.is_ascii_digit()
    {
        *i += 1;
        Some((val * 10 + i16::from(second - b'0'), 2))
    } else {
        Some((val, 1))
    }
}

/// Parse `PyYAML`'s timestamp pattern. When `strict_date_only` is true
/// (implicit resolver), a date without time requires 2-digit month and
/// day (`YYYY-MM-DD`); when false (`!!timestamp` constructor), 1-or-2
/// digit month and day are accepted for dates too.
fn parse_timestamp(s: &str, strict_date_only: bool) -> Option<TimestampParts> {
    let b = s.as_bytes();
    let mut i = 0;
    let year = read_exact_digits(b, &mut i, 4)?;
    if b.get(i) != Some(&b'-') {
        return None;
    }
    i += 1;
    let (month, month_len) = read_1_or_2_digits(b, &mut i)?;
    if b.get(i) != Some(&b'-') {
        return None;
    }
    i += 1;
    let (day, day_len) = read_1_or_2_digits(b, &mut i)?;
    if i == b.len() {
        if strict_date_only && (month_len != 2 || day_len != 2) {
            return None;
        }
        return Some(TimestampParts {
            year,
            month,
            day,
            time: None,
            offset: None,
        });
    }
    match b.get(i) {
        Some(b'T' | b't') => i += 1,
        Some(b' ' | b'\t') => {
            while matches!(b.get(i), Some(b' ' | b'\t')) {
                i += 1;
            }
        }
        _ => return None,
    }
    let (hour, _) = read_1_or_2_digits(b, &mut i)?;
    if b.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let minute = read_exact_digits(b, &mut i, 2)?;
    if b.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let second = read_exact_digits(b, &mut i, 2)?;
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if i == b.len() {
        return Some(TimestampParts {
            year,
            month,
            day,
            time: Some((hour, minute, second)),
            offset: None,
        });
    }
    while matches!(b.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let offset = match b.get(i) {
        Some(b'Z') if i + 1 == b.len() => None,
        Some(b'-' | b'+') => {
            i += 1;
            let (tz_hour, _) = read_1_or_2_digits(b, &mut i)?;
            let tz_min = if b.get(i) == Some(&b':') {
                i += 1;
                read_exact_digits(b, &mut i, 2)?
            } else {
                0
            };
            if i != b.len() {
                return None;
            }
            Some((tz_hour, tz_min))
        }
        _ => return None,
    };
    Some(TimestampParts {
        year,
        month,
        day,
        time: Some((hour, minute, second)),
        offset,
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
/// ([`scalar_fits`]). Any other tag is the caller's (`constructed_text`).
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
        "bool" => {
            text.eq_ignore_ascii_case("yes")
                || text.eq_ignore_ascii_case("no")
                || text.eq_ignore_ascii_case("true")
                || text.eq_ignore_ascii_case("false")
                || text.eq_ignore_ascii_case("on")
                || text.eq_ignore_ascii_case("off")
        }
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
    let plain = if text.contains('_') {
        Cow::Owned(text.replace('_', ""))
    } else {
        Cow::Borrowed(text)
    };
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
    let plain = if text.is_ascii()
        && !text.contains('_')
        && !text.bytes().any(|b| b.is_ascii_uppercase())
    {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.replace('_', "").to_lowercase())
    };
    let value = unsigned(&plain);
    // Without a `:` the one part is the value, as Python's `float()`
    // reads it.
    matches!(value, ".inf" | ".nan")
        || value
            .split(':')
            .all(|part| part.trim().parse::<f64>().is_ok())
}

/// `construct_yaml_timestamp`: the pattern matches (Python's `$` also
/// before a final line break), and Python's `date`, `datetime` and
/// `timezone` take the parts: a date that exists from year 1, a time
/// within the day, an offset under 24 hours. jiff checks the date and
/// the time
/// (<https://docs.rs/jiff/1.1.1/jiff/civil/struct.Date.html#method.new>,
/// <https://docs.rs/jiff/1.1.1/jiff/civil/struct.Time.html#method.new>:
/// no leap second). Why not jiff alone: its dates start at year -9999,
/// Python's at 1; and its `Offset` takes up to ±25:59:59
/// (<https://docs.rs/jiff/1.1.1/jiff/tz/struct.Offset.html#method.from_seconds>),
/// Python's `timezone` less than 24 hours; and the pattern is `PyYAML`'s.
fn constructs_timestamp(text: &str) -> bool {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let Some(parts) = parse_timestamp(text, false) else {
        return false;
    };
    let small = |value: i16| i8::try_from(value).unwrap_or(i8::MAX);
    if parts.year == 0
        || jiff::civil::Date::new(parts.year, small(parts.month), small(parts.day)).is_err()
    {
        return false;
    }
    let time = parts.time.is_none_or(|(hour, minute, second)| {
        jiff::civil::Time::new(small(hour), small(minute), small(second), 0).is_ok()
    });
    let offset = parts
        .offset
        .is_none_or(|(hours, minutes)| hours * 60 + minutes < 24 * 60);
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
mod tests;
