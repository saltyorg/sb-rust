//! Plain scalars resolved as sb-go's YAML library (yaml.v3) resolves them
//! (config spec, "Schema rules": sb follows yaml.v3's result where saphyr
//! would differ). saphyr's loader keeps each scalar's source text, style
//! and tag (`early_parse(false)`); this is yaml.v3's `resolve` (go.yaml.in
//! yaml v3.0.5, `resolve.go`, and `decode.go`'s quoted-string rule) over
//! them. Domain code: saphyr's own resolver is YAML 1.2's core schema (no
//! leading-zero octal, `0b`, underscores, u64 or timestamps), and jiff's
//! strptime differs from Go's `time.Parse` (it turns second 60 into 59,
//! skips leading spaces, reads at most 9 fraction digits and only after
//! `.`), so only its date check is used ([`valid_date`]). One
//! difference: `!!binary` text stays as written (yaml.v3 decodes the
//! base64; config spec, differences).

use std::borrow::Cow;

use saphyr::{ScalarStyle, Tag};

/// A scalar's value as yaml.v3 decodes it into Go's `interface{}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// yaml.v3's `int`, `int64` and `uint64`, together.
    Int(i128),
    Float(f64),
    Str(String),
    /// A date or date-time yaml.v3 decodes as Go's `time.Time` (kept as
    /// its text).
    Timestamp(String),
}

/// The core schema's tag prefix, which `!!` stands for.
const CORE: &str = "tag:yaml.org,2002:";

/// What yaml.v3 resolved a scalar to, with the tag it names that by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolved {
    Null,
    Bool,
    Int,
    Float,
    Str,
    Timestamp,
}

impl Resolved {
    fn tag(self) -> &'static str {
        match self {
            Self::Null => "!!null",
            Self::Bool => "!!bool",
            Self::Int => "!!int",
            Self::Float => "!!float",
            Self::Str => "!!str",
            Self::Timestamp => "!!timestamp",
        }
    }
}

/// A tag in yaml.v3's short form (`!!int`), or the tag as written: the
/// core prefix shortened whether it came as `!!` or verbatim
/// (`!<tag:yaml.org,2002:int>`), as Go's `shortTag`.
fn short_tag(tag: &Tag) -> String {
    let full = sb_cli_core::config::yaml::tag_text(tag);
    match full.strip_prefix(CORE) {
        Some(rest) => format!("!!{rest}"),
        None => full,
    }
}

/// `text`, written in `style` with `tag`, as yaml.v3 resolves it, or
/// yaml.v3's error for a tag the text doesn't fit.
///
/// # Errors
///
/// yaml.v3's "cannot decode" text when `tag` doesn't fit `text`.
pub fn resolve(text: &str, style: ScalarStyle, tag: Option<&Tag>) -> Result<Value, String> {
    let mut tag = tag.map_or_default(short_tag);
    // decode.go: an untagged (or `!`) quoted, literal or folded scalar is
    // a string, as is anything tagged `!!str`.
    let styled = !matches!(style, ScalarStyle::Plain);
    if tag == "!!str" || (styled && (tag.is_empty() || tag == "!")) {
        return Ok(Value::Str(text.to_string()));
    }
    // A plain scalar's non-specific `!` resolves as if untagged (yaml.v3
    // decodes `! 12` as 12).
    if tag == "!" {
        tag.clear();
    }
    // resolve.go: tags it can't resolve leave the text a string.
    if !matches!(
        tag.as_str(),
        "" | "!!bool" | "!!int" | "!!float" | "!!null" | "!!timestamp"
    ) {
        return Ok(Value::Str(text.to_string()));
    }
    let (resolved, value) = untagged(text, &tag);
    if tag.is_empty() || tag == resolved.tag() {
        return Ok(value);
    }
    // A `!!float` takes yaml.v3's int and int64, as a float (not a
    // uint64, beyond i64).
    if let ("!!float", Value::Int(int)) = (tag.as_str(), &value)
        && let Ok(int) = i64::try_from(*int)
    {
        #[expect(
            clippy::cast_precision_loss,
            reason = "Go's float64(int64): rounded to the nearest f64, as yaml.v3 decodes it (CONSTRAINTS.md E2)"
        )]
        return Ok(Value::Float(int as f64));
    }
    Err(format!(
        "cannot decode {} `{text}` as a {tag}",
        resolved.tag()
    ))
}

/// resolve.go's resolution of `text` by its first character, as for a
/// plain scalar; `tag` only decides whether timestamps are tried.
fn untagged(text: &str, tag: &str) -> (Resolved, Value) {
    let string = || (Resolved::Str, Value::Str(text.to_string()));
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return (Resolved::Null, Value::Null),
        "true" | "True" | "TRUE" => return (Resolved::Bool, Value::Bool(true)),
        "false" | "False" | "FALSE" => return (Resolved::Bool, Value::Bool(false)),
        ".nan" | ".NaN" | ".NAN" => return (Resolved::Float, Value::Float(f64::NAN)),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            return (Resolved::Float, Value::Float(f64::INFINITY));
        }
        "-.inf" | "-.Inf" | "-.INF" => return (Resolved::Float, Value::Float(f64::NEG_INFINITY)),
        _ => {}
    }
    match text.bytes().next() {
        Some(b'.') => {
            float_after_dot(text).map_or_else(string, |f| (Resolved::Float, Value::Float(f)))
        }
        Some(b'+' | b'-' | b'0'..=b'9') => {
            if (tag.is_empty() || tag == "!!timestamp") && is_timestamp(text) {
                return (Resolved::Timestamp, Value::Timestamp(text.to_string()));
            }
            let plain = if text.contains('_') {
                Cow::Owned(text.replace('_', ""))
            } else {
                Cow::Borrowed(text)
            };
            if let Some(int) = go_parse_int(&plain, true) {
                return (Resolved::Int, Value::Int(int));
            }
            if let Some(int) = go_parse_int(&plain, false) {
                return (Resolved::Int, Value::Int(int));
            }
            if let Some(float) = yaml_style_float(&plain) {
                return (Resolved::Float, Value::Float(float));
            }
            // resolve.go's later `0b`/`0o` branches only repeat what
            // `ParseInt(_, 0, 64)` already accepted.
            string()
        }
        _ => string(),
    }
}

/// Go's `strconv.ParseInt(s, 0, 64)` (`signed`) or `ParseUint(s, 0, 64)`:
/// an optional sign (signed only), then `0x`, `0o` or `0b` in either case,
/// a leading `0` for octal, or decimal; within i64 or u64.
fn go_parse_int(s: &str, signed: bool) -> Option<i128> {
    let (negative, rest) = if signed {
        match s.as_bytes().first()? {
            b'+' => (false, &s[1..]),
            b'-' => (true, &s[1..]),
            _ => (false, s),
        }
    } else {
        (false, s)
    };
    let (radix, digits) = match rest.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &rest[2..]),
        [b'0', b'o' | b'O', ..] => (8, &rest[2..]),
        [b'0', b'b' | b'B', ..] => (2, &rest[2..]),
        [b'0', _, ..] => (8, &rest[1..]),
        _ => (10, rest),
    };
    // `from_str_radix` takes a sign and refuses nothing empty itself:
    // digits only, then it refuses an empty string.
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let magnitude = i128::from(u64::from_str_radix(digits, radix).ok()?);
    let value = if negative { -magnitude } else { magnitude };
    let range = if signed {
        i128::from(i64::MIN)..=i128::from(i64::MAX)
    } else {
        0..=i128::from(u64::MAX)
    };
    range.contains(&value).then_some(value)
}

/// Whether `s` matches resolve.go's `yamlStyleFloat`,
/// `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`: a sign, then
/// `.` and digits or digits with an optional `.` and digits, then an
/// optional exponent with its digits. Matched by hand, the same answer as
/// regex's match of the pattern (a test compares them on every short text
/// of the characters that matter): why not regex, its compile was part
/// of the fixed patterns' 1.9 M instructions in validate-config
/// (`rules.rs`); no part of it needs a step back.
fn yaml_style_float_text(s: &str) -> bool {
    let b = s.as_bytes();
    let mut at = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    let digits = |at: &mut usize| {
        let start = *at;
        while b.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at > start
    };
    if b.get(at) == Some(&b'.') {
        at += 1;
        if !digits(&mut at) {
            return false;
        }
    } else {
        if !digits(&mut at) {
            return false;
        }
        if b.get(at) == Some(&b'.') {
            at += 1;
            digits(&mut at);
        }
    }
    if matches!(b.get(at), Some(b'e' | b'E')) {
        at += 1;
        at += usize::from(matches!(b.get(at), Some(b'-' | b'+')));
        if !digits(&mut at) {
            return false;
        }
    }
    at == b.len()
}

/// `yamlStyleFloat`, then Go's `ParseFloat`, which refuses a value past
/// f64's range.
fn yaml_style_float(s: &str) -> Option<f64> {
    if !yaml_style_float_text(s) {
        return None;
    }
    s.parse::<f64>().ok().filter(|f| f.is_finite())
}

/// Go's `ParseFloat` on text starting with `.` (resolve.go's `.` branch,
/// which skips the pattern): underscores allowed only between digits (Go's
/// `underscoreOK`), then the digits; nothing else Go reads starts with a
/// dot.
fn float_after_dot(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let digit_at = |at: Option<usize>| at.and_then(|at| b.get(at)).is_some_and(u8::is_ascii_digit);
    let between_digits = b
        .iter()
        .enumerate()
        .all(|(at, &c)| c != b'_' || (digit_at(at.checked_sub(1)) && digit_at(Some(at + 1))));
    if !between_digits {
        return None;
    }
    yaml_style_float(&s.replace('_', ""))
}

/// resolve.go's `parseTimestamp`: four digits and `-`, then one of
/// `allowedTimestampFormats` as Go's `time.Parse` reads it.
fn is_timestamp(s: &str) -> bool {
    let Some(year) = s.get(..4).filter(|y| y.bytes().all(|b| b.is_ascii_digit())) else {
        return false;
    };
    let Some(rest) = s[4..].strip_prefix('-') else {
        return false;
    };
    let (date, time) = match rest.find(['T', 't', ' ']) {
        Some(at) => (&rest[..at], Some((rest.as_bytes()[at], &rest[at + 1..]))),
        None => (rest, None),
    };
    // Four ASCII digits always parse.
    if !valid_date(year.parse().unwrap_or_default(), date) {
        return false;
    }
    match time {
        None => true,
        // `2006-1-2 15:4:5.999999999`: no zone; Go's layout space takes a
        // run of spaces.
        Some((b' ', rest)) => valid_time(rest.trim_start_matches(' ')).is_some_and(str::is_empty),
        // `2006-1-2T15:4:5.999999999Z07:00`: a zone, `Z` or `±hh:mm`.
        Some((_, rest)) => valid_time(rest).is_some_and(valid_zone),
    }
}

/// Go's `getnum(_, false)`: one or two digits, and what follows them.
fn one_or_two_digits(s: &str) -> Option<(u32, &str)> {
    let n = s.bytes().take(2).take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    Some((s[..n].parse().ok()?, &s[n..]))
}

/// `1-2` of `2006-1-2` in `year`: a month and a day of one or two digits,
/// a date that exists (jiff's `Date::new`, leap years included:
/// <https://docs.rs/jiff/1.1.1/jiff/civil/struct.Date.html#method.new>;
/// Go's years 0 to 9999 are within its range).
fn valid_date(year: i16, s: &str) -> bool {
    let Some((month, rest)) = one_or_two_digits(s) else {
        return false;
    };
    let Some((day, rest)) = rest.strip_prefix('-').and_then(one_or_two_digits) else {
        return false;
    };
    // One or two digits: at most 99.
    let small = |value: u32| i8::try_from(value).unwrap_or(i8::MAX);
    rest.is_empty() && jiff::civil::Date::new(year, small(month), small(day)).is_ok()
}

/// `15:4:5.999999999`: hour, minute and second of one or two digits in
/// range, then an optional fraction (Go reads any number of digits past
/// the layout's nine); what follows it.
fn valid_time(s: &str) -> Option<&str> {
    let (hour, rest) = one_or_two_digits(s)?;
    let (minute, rest) = one_or_two_digits(rest.strip_prefix(':')?)?;
    let (second, rest) = one_or_two_digits(rest.strip_prefix(':')?)?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    match rest.strip_prefix(['.', ',']) {
        Some(frac) => {
            let n = frac.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0).then(|| &frac[n..])
        }
        None => Some(rest),
    }
}

/// `Z07:00`: `Z`, or a sign and `hh:mm` with the hour up to 24 and the
/// minute up to 60, as Go's `time.Parse` checks them.
fn valid_zone(s: &str) -> bool {
    if s == "Z" {
        return true;
    }
    let b = s.as_bytes();
    let two = |at: usize| s.get(at..at + 2).and_then(|t| t.parse::<u32>().ok());
    b.len() == 6
        && matches!(b[0], b'+' | b'-')
        && b[3] == b':'
        && b[1..3].iter().chain(&b[4..6]).all(u8::is_ascii_digit)
        && two(1).is_some_and(|hour| hour <= 24)
        && two(4).is_some_and(|minute| minute <= 60)
}

/// Whether YAML 1.1, as Ansible's loader reads it, reads the plain,
/// untagged scalar `value` as a string: none of `PyYAML`'s implicit
/// resolvers matches it (cli-core's `yaml::yaml11_implicit`, which the
/// YAML entry resolves with too).
#[must_use]
pub fn is_yaml11_string(value: &str) -> bool {
    sb_cli_core::config::yaml::yaml11_implicit(value).is_none()
}

#[cfg(test)]
mod tests;
