//! A design's replace rules, on fancy-regex with PCRE2's meaning.
//!
//! Ported from boxes 2.3.2's `src/regulex.c` and `apply_substitutions` in
//! `src/input.c` (Copyright (c) 1999-2026 Thomas Jensen and the boxes
//! contributors, GPL-3.0-only). boxes compiles each pattern with PCRE2
//! and no options: no UTF or UCP mode, so `\d`, `\w`, `\s` and `\b` are
//! ASCII, which the pattern is rewritten to say; and it substitutes with
//! `PCRE2_SUBSTITUTE_EXTENDED`, whose replacement syntax is read here.
//! fancy-regex hands a pattern without lookaround or backreferences to
//! regex's engine and runs the rest on its backtracking one (boxes spec,
//! Tech Stack); a `\b` or `\B`, spelled out as lookaround below, makes a
//! pattern one for the backtracking engine.
//! <https://docs.rs/fancy-regex/0.20.2/fancy_regex/struct.RegexBuilder.html>

use std::cell::{Cell, OnceCell};

use fancy_regex::{Captures, Regex, RegexBuilder, RegexInput};

/// The rule's limits (boxes spec, "Limits"): regex's compiled size and
/// the backtracking steps of a match.
const SIZE_LIMIT: usize = 10 * 1024 * 1024;
const BACKTRACK_LIMIT: usize = 1_000_000;
/// sb's limits on a rule: its pattern's characters, and the instructions
/// of fancy-regex's own program for it (a `\b` alone takes a few dozen).
pub(crate) const MAX_PATTERN: usize = 4096;
const MAX_PROGRAM: usize = 100_000;
/// sb's limit on a rule's result for one line: past it the box can't fit
/// in its own limit (`generate::MAX_OUTPUT`).
pub(crate) const MAX_RESULT: usize = 1024 * 1024;
/// sb's work budget for all the rules of one drawing: the text each
/// search may scan, added up (a search from a place counts what's left of
/// the line, and one more, whatever it finds: a lookahead may read to the
/// line's end). A mebibyte of 72-column text through `headline` takes
/// about 20 Mi of it; a search that reads to the line's end at each of
/// 16,000 characters, 128 Mi, in about a quarter of a second.
pub(crate) const MAX_WORK: u64 = 128 * 1024 * 1024;

/// Why a rule failed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    /// The engine's or the replacement's reason.
    Reason(String),
    /// Its result passed [`MAX_RESULT`].
    TooLarge,
    /// The rules passed [`MAX_WORK`].
    Work,
}

impl From<String> for Fail {
    fn from(reason: String) -> Self {
        Self::Reason(reason)
    }
}

/// What's left of [`MAX_WORK`] for one drawing.
#[derive(Debug)]
pub(crate) struct Budget(Cell<u64>);

impl Budget {
    pub(crate) fn new(units: u64) -> Self {
        Self(Cell::new(units))
    }

    /// Takes `units`, or fails when they're more than what's left.
    fn take(&self, units: usize) -> Result<(), Fail> {
        let units = u64::try_from(units).unwrap_or(u64::MAX);
        let left = self.0.get().checked_sub(units).ok_or(Fail::Work)?;
        self.0.set(left);
        Ok(())
    }
}

/// PCRE2's ASCII classes without UCP.
const DIGIT: &str = "0-9";
const WORD: &str = "0-9A-Za-z_";
const SPACE: &str = r"\t\n\x0B\x0C\r ";
/// PCRE2's `\h` and `\v`.
const HSPACE: &str = r"\t \xA0\x{1680}\x{180E}\x{2000}-\x{200A}\x{202F}\x{205F}\x{3000}";
const VSPACE: &str = r"\n\x0B\x0C\r\x{85}\x{2028}\x{2029}";

/// The class a PCRE2 escape stands for, as a class body and whether it
/// is negated.
fn class_escape(c: char) -> Option<(&'static str, bool)> {
    Some(match c {
        'd' => (DIGIT, false),
        'D' => (DIGIT, true),
        'w' => (WORD, false),
        'W' => (WORD, true),
        's' => (SPACE, false),
        'S' => (SPACE, true),
        'h' => (HSPACE, false),
        'H' => (HSPACE, true),
        'v' => (VSPACE, false),
        'V' => (VSPACE, true),
        _ => return None,
    })
}

/// The pattern in fancy-regex's syntax with PCRE2's meaning: the ASCII
/// classes and word boundaries spelled out, `\e` and `\a` as hex.
///
/// Why not `RegexBuilder::unicode_mode(false)`: on `&str` input it refuses
/// `\W`, `\D`, `\S`, `.` and `\p{..}` (they could match inside a UTF-8
/// sequence), which PCRE2 takes; and its ASCII `\b` is per regex, where
/// the rest of the pattern keeps Unicode's `.`.
fn translate(pattern: &[char]) -> String {
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut in_class = false;
    let mut class_start = false;
    let mut i = 0;
    while i < pattern.len() {
        let c = pattern[i];
        i += 1;
        if c != '\\' {
            if in_class {
                // A `]` first in a class is a literal one.
                if c == ']' && !class_start {
                    in_class = false;
                }
                class_start = class_start && c == '^';
            } else if c == '[' {
                in_class = true;
                class_start = true;
            }
            out.push(c);
            continue;
        }
        class_start = false;
        let Some(&e) = pattern.get(i) else {
            out.push('\\');
            break;
        };
        i += 1;
        match (class_escape(e), in_class) {
            (Some((body, false)), true) => out.push_str(body),
            (Some((body, negated)), _) => {
                out.push_str(if negated { "[^" } else { "[" });
                out.push_str(body);
                out.push(']');
            }
            (None, _) => {
                match e {
                    'e' => out.push_str(r"\x1B"),
                    'a' => out.push_str(r"\x07"),
                    'b' if !in_class => {
                        out.push_str("(?:(?<=[0-9A-Za-z_])(?![0-9A-Za-z_])|(?<![0-9A-Za-z_])(?=[0-9A-Za-z_]))");
                    }
                    'B' if !in_class => {
                        out.push_str("(?:(?<=[0-9A-Za-z_])(?=[0-9A-Za-z_])|(?<![0-9A-Za-z_])(?![0-9A-Za-z_]))");
                    }
                    _ => {
                        out.push('\\');
                        out.push(e);
                    }
                }
            }
        }
    }
    out
}

/// PCRE2's reasons a substitution fails (`pcre2_get_error_message`).
const BAD_REPLACEMENT: &str = "invalid replacement string";
const BAD_ESCAPE: &str = "bad escape sequence in replacement string";
const UNCLOSED: &str = "expected closing curly bracket in replacement string";
const BAD_SUBSTITUTION: &str = "bad substitution in replacement string";
const UNKNOWN: &str = "unknown substring";
const UNSET: &str = "requested value is not set";

/// PCRE2 10.46's case forcing: what the next characters become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToCase {
    Keep,
    Lower,
    Upper,
    /// The first upper, the rest lower (`\u`, `\u\L`).
    Title,
    /// The first lower, the rest upper (`\l\U`).
    ReverseTitle,
}

/// One substitution's writer (`pcre2_substitute`'s replacement loop, in
/// `PCRE2_SUBSTITUTE_EXTENDED` mode, as PCRE2 10.46 has it): the
/// replacement is read for each match, a conditional's text only when it
/// is chosen.
///
/// Why not fancy-regex's `Expander`: it has no `${n:-..}` or
/// `${n:+..:..}`, no `\U`, `\L`, `\u`, `\l`, `\E` or `\Q`, no `$&`,
/// `` $` ``, `$'` or `$_`, and it writes an unknown group as nothing where
/// PCRE2 fails the substitution.
struct Writer<'r, 't> {
    rep: &'r [char],
    re: &'r Regex,
    text: &'t str,
    start: usize,
    end: usize,
    caps: Option<&'r Captures<'t, str>>,
    to: ToCase,
    /// The forcing is for one character (`\u`, `\l`).
    single: bool,
    /// Inside `\Q...\E`.
    literal: bool,
    out: String,
    /// The result passed [`MAX_RESULT`]: nothing more is written.
    full: bool,
}

/// The `Writer`'s error once its result is full.
const FULL: &str = "";

/// ASCII case, as PCRE2's default tables give it without UTF or UCP.
fn cased(c: char, upper: bool) -> char {
    if upper {
        c.to_ascii_uppercase()
    } else {
        c.to_ascii_lowercase()
    }
}

/// A decimal digit's value.
fn digit(c: char) -> usize {
    c.to_digit(10)
        .and_then(|d| usize::try_from(d).ok())
        .unwrap_or(0)
}

/// `read_name_subst`: a group's name, word characters.
fn name_len(s: &[char]) -> usize {
    s.iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
        .count()
}

impl Writer<'_, '_> {
    /// `default_substitute_case_callout`: `chars` written with the
    /// forcing in force.
    fn emit(&mut self, chars: &str) {
        if self.full || self.out.len() + chars.len() > MAX_RESULT {
            self.full = true;
            return;
        }
        if self.to == ToCase::Keep || chars.is_empty() {
            self.out.push_str(chars);
            return;
        }
        let (first, rest) = match self.to {
            ToCase::Upper => (true, true),
            ToCase::Title => {
                self.to = ToCase::Lower;
                (true, false)
            }
            ToCase::ReverseTitle => {
                self.to = ToCase::Upper;
                (false, true)
            }
            _ => (false, false),
        };
        let single = self.single;
        if single {
            self.to = ToCase::Keep;
        }
        let mut it = chars.chars();
        if let Some(c) = it.next() {
            self.out.push(cased(c, first));
        }
        for c in it {
            self.out.push(if single { c } else { cased(c, rest) });
        }
    }

    fn emit_char(&mut self, c: char) {
        let mut b = [0; 4];
        self.emit(c.encode_utf8(&mut b));
    }

    /// A group's text: `None` unset; unknown groups are an error.
    fn group(&self, g: usize) -> Result<Option<&str>, String> {
        if g >= self.re.captures_len() {
            return Err(UNKNOWN.into());
        }
        Ok(match self.caps {
            Some(c) => c.get(g).map(|m| m.as_str()),
            None => Some(&self.text[self.start..self.end]),
        })
    }

    /// The replacement from `i` to `end`; `depth` counts the nested
    /// conditionals' texts (PCRE2's stack holds ten).
    fn write(&mut self, mut i: usize, end: usize, depth: usize) -> Result<(), String> {
        while i < end {
            if self.full {
                return Err(FULL.into());
            }
            let c = self.rep[i];
            if self.literal {
                if c == '\\' && self.rep.get(i + 1) == Some(&'E') && i + 1 < end {
                    self.literal = false;
                    i += 2;
                } else {
                    self.emit_char(c);
                    i += 1;
                }
            } else if c == '$' {
                i = self.dollar(i + 1, end, depth)?;
            } else if c == '\\' {
                i = self.escape(i, end)?;
            } else {
                self.emit_char(c);
                i += 1;
            }
        }
        Ok(())
    }

    /// After a `$`: `$$`, `$&`, `` $` ``, `$'`, `$_`, `$n`, `$name`,
    /// `${n}`, `$<name>`, `${*MARK}`, `${n:-text}`, `${n:+set:unset}`.
    fn dollar(&mut self, mut i: usize, end: usize, depth: usize) -> Result<usize, String> {
        let Some(&next) = self.rep.get(i).filter(|_| i < end) else {
            return Err(BAD_REPLACEMENT.into());
        };
        let whole = (self.start, self.end);
        let text = self.text;
        let piece = match next {
            '$' => Some("$"),
            '&' => Some(&text[whole.0..whole.1]),
            '`' => Some(&text[..whole.0]),
            '\'' => Some(&text[whole.1..]),
            '_' => Some(text),
            _ => None,
        };
        if let Some(piece) = piece {
            self.emit(piece);
            return Ok(i + 1);
        }
        let parens = next == '{';
        let angle = next == '<';
        if parens || angle {
            i += 1;
            if i >= end {
                return Err(BAD_REPLACEMENT.into());
            }
        }
        if !angle && self.rep[i] == '*' {
            // Only *MARK is known, and fancy-regex sets no marks.
            let n = name_len(&self.rep[i + 1..end]);
            let name: String = self.rep[i + 1..i + 1 + n].iter().collect();
            let after = i + 1 + n;
            if name != "MARK" {
                return Err(BAD_REPLACEMENT.into());
            }
            if !parens {
                return Ok(after);
            }
            if self.rep.get(after) != Some(&'}') || after >= end {
                return Err(UNCLOSED.into());
            }
            return Ok(after + 1);
        }
        let (reference, after) = self.reference(i, end, angle)?;
        i = after;
        let mut branch = None;
        if parens {
            if i + 2 < end && self.rep[i] == ':' {
                let special = self.rep[i + 1];
                if special != '+' && special != '-' {
                    return Err(BAD_SUBSTITUTION.into());
                }
                let text1 = i + 2;
                let text1_end = self.text_end(text1, end, special == '-')?;
                let mut text2 = (text1_end, text1_end);
                i = text1_end;
                if special == '+' && self.rep.get(i) == Some(&':') {
                    let text2_end = self.text_end(i + 1, end, true)?;
                    text2 = (i + 1, text2_end);
                    i = text2_end;
                }
                branch = Some((special, (text1, text1_end), text2));
            } else if i >= end || self.rep[i] != '}' {
                return Err(UNCLOSED.into());
            }
            i += 1;
        }
        if angle {
            if self.rep.get(i) != Some(&'>') || i >= end {
                return Err(BAD_REPLACEMENT.into());
            }
            i += 1;
        }
        let group = match reference {
            Ok(g) => g,
            Err(name) => self.named(&name)?,
        };
        let value = self.group(group)?.map(str::to_owned);
        match (branch, value) {
            (None | Some(('-', _, _)), Some(v)) => self.emit(&v),
            (None, None) => return Err(UNSET.into()),
            (Some((special, set, unset)), value) => {
                if depth >= 10 {
                    return Err(BAD_REPLACEMENT.into());
                }
                let (a, b) = if special == '-' || value.is_none() {
                    if special == '-' { set } else { unset }
                } else {
                    set
                };
                self.write(a, b, depth + 1)?;
            }
        }
        Ok(i)
    }

    /// A named group's index.
    fn named(&self, name: &str) -> Result<usize, String> {
        self.re
            .capture_names()
            .position(|g| g == Some(name))
            .ok_or_else(|| UNKNOWN.to_owned())
    }

    /// A group by number (`Ok`) or name (`Err`), `$<...>` taking names
    /// only, and the index after it.
    fn reference(
        &self,
        i: usize,
        end: usize,
        angle: bool,
    ) -> Result<(Result<usize, String>, usize), String> {
        let top = self.re.captures_len() - 1;
        if !angle && self.rep[i].is_ascii_digit() {
            let mut group = 0usize;
            let mut j = i;
            while j < end && self.rep[j].is_ascii_digit() {
                group = group * 10 + digit(self.rep[j]);
                j += 1;
                if j > i + 1 && group > top {
                    return Err(UNKNOWN.into());
                }
            }
            return Ok((Ok(group), j));
        }
        let n = name_len(&self.rep[i..end]);
        if n == 0 {
            return Err(BAD_REPLACEMENT.into());
        }
        Ok((Err(self.rep[i..i + n].iter().collect()), i + n))
    }

    /// `find_text_end`: the `}` (or with `last` false a `:`) that ends a
    /// conditional's text, past escapes and nested `${...}`.
    fn text_end(&self, mut i: usize, end: usize, last: bool) -> Result<usize, String> {
        let mut nest = 0;
        let mut literal = false;
        while i < end {
            let c = self.rep[i];
            if literal {
                if c == '\\' && i + 1 < end && self.rep[i + 1] == 'E' {
                    literal = false;
                    i += 1;
                }
            } else if c == '}' {
                if nest == 0 {
                    return Ok(i);
                }
                nest -= 1;
            } else if c == ':' && !last && nest == 0 {
                return Ok(i);
            } else if c == '$' {
                if i + 1 < end && self.rep[i + 1] == '{' {
                    nest += 1;
                    i += 1;
                }
            } else if c == '\\' {
                if i + 1 < end && matches!(self.rep[i + 1], 'L' | 'l' | 'U' | 'u') {
                    i += 2;
                    continue;
                }
                let (escape, after) = self.check_escape(i + 1, end)?;
                literal = escape == Escape::Quote;
                i = after - 1;
            }
            i += 1;
        }
        Err(UNCLOSED.into())
    }

    /// A backslash: the case forcing first, then PCRE2's `check_escape`.
    fn escape(&mut self, i: usize, end: usize) -> Result<usize, String> {
        let next = if i + 1 < end {
            self.rep.get(i + 1).copied()
        } else {
            None
        };
        let then = |a: char, b: char| i + 4 < end && self.rep[i + 2] == a && self.rep[i + 3] == b;
        let (to, single, used) = match next {
            Some('L') => (ToCase::Lower, false, 2),
            // \l\U: Perl's reverse title case.
            Some('l') if then('\\', 'U') => (ToCase::ReverseTitle, false, 4),
            Some('l') => (ToCase::Lower, true, 2),
            Some('U') => (ToCase::Upper, false, 2),
            // \u\L: Perl's title case.
            Some('u') if then('\\', 'L') => (ToCase::Title, false, 4),
            Some('u') => (ToCase::Title, true, 2),
            _ => {
                let (escape, after) = self.check_escape(i + 1, end)?;
                match escape {
                    Escape::Char(c) => self.emit_char(c),
                    Escape::Group(g) => {
                        let value = self.group(g)?.ok_or(UNSET)?.to_owned();
                        self.emit(&value);
                    }
                    Escape::Named(name) => {
                        let g = self.named(&name)?;
                        let value = self.group(g)?.ok_or(UNSET)?.to_owned();
                        self.emit(&value);
                    }
                    Escape::Quote => self.literal = true,
                    Escape::End => {
                        self.to = ToCase::Keep;
                        self.single = false;
                    }
                }
                return Ok(after);
            }
        };
        self.to = to;
        self.single = single;
        Ok(i + used)
    }

    /// `check_escape` for a substitution, from the character after the
    /// backslash: what it means and the index after it.
    fn check_escape(&self, i: usize, end: usize) -> Result<(Escape, usize), String> {
        let Some(&c) = self.rep.get(i).filter(|_| i < end) else {
            return Err(BAD_ESCAPE.into());
        };
        let rest = &self.rep[i + 1..end];
        let char_at = |e: char| Ok((Escape::Char(e), i + 1));
        match c {
            'a' => char_at('\u{7}'),
            'b' => char_at('\u{8}'),
            'e' => char_at('\u{1b}'),
            'f' => char_at('\u{c}'),
            'n' => char_at('\n'),
            'r' => char_at('\r'),
            't' => char_at('\t'),
            'v' => char_at('\u{b}'),
            'E' => Ok((Escape::End, i + 1)),
            'Q' => Ok((Escape::Quote, i + 1)),
            'x' => {
                let (code, used) = hex(rest)?;
                Ok((Escape::Char(code), i + 1 + used))
            }
            'o' => {
                let (code, used) = braced(rest, 8)?;
                Ok((Escape::Char(code), i + 1 + used))
            }
            'c' => match rest.first() {
                Some(&x) if (' '..='~').contains(&x) => {
                    let code = u32::from(x.to_ascii_uppercase()) ^ 0x40;
                    Ok((Escape::Char(char::from_u32(code).unwrap_or('\0')), i + 2))
                }
                _ => Err(BAD_ESCAPE.into()),
            },
            'g' => {
                let close = rest.iter().position(|&x| x == '>');
                let (Some('<'), Some(close)) = (rest.first(), close) else {
                    return Err(BAD_ESCAPE.into());
                };
                let inner = &rest[1..close];
                let text: String = inner.iter().collect();
                // A number, all digits; else a name, resolved where it's used.
                let escape = if inner.first().is_some_and(char::is_ascii_digit) {
                    Escape::Group(text.parse().map_err(|_| BAD_ESCAPE)?)
                } else if inner.is_empty() || name_len(inner) != inner.len() {
                    return Err(BAD_ESCAPE.into());
                } else {
                    Escape::Named(text)
                };
                Ok((escape, i + 2 + close))
            }
            '0'..='9' => Ok(self.digits(i, end)),
            c if c.is_ascii_alphanumeric() => Err(BAD_ESCAPE.into()),
            c => char_at(c),
        }
    }

    /// `\0`, `\1`..: Perl's rule: one digit, a first digit 8 or 9, or a
    /// number no larger than the groups is a group; else up to three
    /// octal digits.
    fn digits(&self, i: usize, end: usize) -> (Escape, usize) {
        let run = self.rep[i..end]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let number: usize = self.rep[i..i + run].iter().fold(0usize, |n, c| {
            n.saturating_mul(10).saturating_add(digit(*c))
        });
        let first = self.rep[i];
        if first != '0' && (number < 10 || first >= '8' || number < self.re.captures_len()) {
            return (Escape::Group(number), i + run);
        }
        let octal = self.rep[i..end]
            .iter()
            .take(3)
            .take_while(|c| ('0'..='7').contains(*c))
            .count();
        let code = self.rep[i..i + octal]
            .iter()
            .fold(0, |n, c| n * 8 + c.to_digit(8).unwrap_or(0));
        (
            Escape::Char(char::from_u32(code).unwrap_or('\0')),
            i + octal,
        )
    }
}

/// What an escape in a replacement stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Escape {
    Char(char),
    Group(usize),
    /// `\g<name>`.
    Named(String),
    /// `\Q`.
    Quote,
    /// `\E`.
    End,
}

/// `\xhh` and `\x{h...}`: the character and the characters read.
fn hex(s: &[char]) -> Result<(char, usize), String> {
    if s.first() == Some(&'{') {
        return braced(s, 16);
    }
    let n = s
        .iter()
        .take(2)
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    let code = s[..n]
        .iter()
        .fold(0, |v, c| v * 16 + c.to_digit(16).unwrap_or(0));
    Ok((char::from_u32(code).unwrap_or('\0'), n))
}

/// `{digits}` in `radix` after `\x` or `\o`.
fn braced(s: &[char], radix: u32) -> Result<(char, usize), String> {
    let close = s.iter().position(|&c| c == '}').ok_or(BAD_ESCAPE)?;
    let digits: String = s.get(1..close).unwrap_or_default().iter().collect();
    let code = u32::from_str_radix(&digits, radix).map_err(|_| BAD_ESCAPE)?;
    let c = char::from_u32(code).ok_or(BAD_ESCAPE)?;
    Ok((c, close + 1))
}

/// Whether a replacement refers to no group but the match, so the
/// match's place suffices (`find`, faster than `captures`).
fn whole_only(rep: &[char]) -> bool {
    let mut i = 0;
    while i < rep.len() {
        match (rep[i], rep.get(i + 1)) {
            ('$', Some(&d)) if d.is_ascii_digit() => {
                let run = rep[i + 1..].iter().take_while(|c| c.is_ascii_digit());
                if run.clone().any(|&c| c != '0') {
                    return false;
                }
                i += 1 + run.count();
            }
            ('$', Some('$' | '&' | '`' | '\'' | '_')) => i += 2,
            ('$', _) => return false,
            ('\\', Some(&e)) if e.is_ascii_digit() || e == 'g' => return false,
            ('\\', Some(_)) => i += 2,
            _ => i += 1,
        }
    }
    true
}

/// A compiled rule.
#[derive(Debug)]
pub(crate) struct Compiled {
    re: Regex,
    /// The pattern again for PCRE2's retry after an empty match
    /// (`PCRE2_NOTEMPTY_ATSTART`), built when first needed: `None` when
    /// the pattern can only match empty.
    not_empty: OnceCell<Option<Regex>>,
    pattern: String,
    replace: Vec<char>,
    /// The replacement uses no group but the match (`find` suffices).
    whole_only: bool,
    global: bool,
}

/// `u32_compile_pattern`.
///
/// # Errors
/// fancy-regex's reason.
pub(crate) fn compile(search: &[char], replace: &[char], global: bool) -> Result<Compiled, String> {
    if search.len() > MAX_PATTERN {
        return Err(format!("pattern longer than {MAX_PATTERN} characters"));
    }
    let pattern = translate(search);
    let re = builder(&pattern).build().map_err(|e| e.to_string())?;
    Ok(Compiled {
        re,
        not_empty: OnceCell::new(),
        pattern,
        replace: replace.to_vec(),
        whole_only: whole_only(replace),
        global,
    })
}

fn builder(pattern: &str) -> RegexBuilder {
    let mut b = RegexBuilder::new(pattern);
    b.backtrack_limit(BACKTRACK_LIMIT)
        .max_prog_size(MAX_PROGRAM)
        .delegate_size_limit(SIZE_LIMIT)
        .delegate_dfa_size_limit(SIZE_LIMIT);
    b
}

/// One match: where it is, and its groups when the replacement needs
/// them.
struct Found<'t> {
    start: usize,
    end: usize,
    caps: Option<Captures<'t, str>>,
}

impl Compiled {
    /// The next match from `pos`; with `anchored`, a non-empty one that
    /// starts at `pos` (`PCRE2_ANCHORED | PCRE2_NOTEMPTY_ATSTART`).
    fn search<'t>(
        &self,
        text: &'t str,
        pos: usize,
        anchored: bool,
        budget: &Budget,
    ) -> Result<Option<Found<'t>>, Fail> {
        budget.take(text.len() - pos + 1)?;
        let re = if anchored {
            let re = self
                .not_empty
                .get_or_init(|| builder(&self.pattern).find_not_empty(true).build().ok());
            match re {
                Some(re) => re,
                None => return Ok(None),
            }
        } else {
            &self.re
        };
        // The retry is anchored where the empty match was: a search on
        // from there would cost the rest of the line at each character.
        let input = || RegexInput::new(text).from_pos(pos).anchored(anchored);
        let found = if self.whole_only {
            re.find_input(input())
                .map_err(|e| e.to_string())?
                .map(|m| Found {
                    start: m.start(),
                    end: m.end(),
                    caps: None,
                })
        } else {
            re.captures_input(input())
                .map_err(|e| e.to_string())?
                .and_then(|c| {
                    let m = c.get(0)?;
                    Some(Found {
                        start: m.start(),
                        end: m.end(),
                        caps: Some(c),
                    })
                })
        };
        Ok(found)
    }

    /// `u32_regex_replace`: `pcre2_substitute`, globally unless `once`.
    /// After an empty match PCRE2 tries a non-empty one at the same place,
    /// then steps on by one character.
    ///
    /// Why not fancy-regex's `replace_all`: it refuses an empty match
    /// right after a match, which PCRE2 takes (`x*` on `xab` gives
    /// `--a-b-`), and it has no anchored non-empty retry.
    ///
    /// # Errors
    /// [`Fail`]: the engine's or the replacement's reason, a result past
    /// [`MAX_RESULT`], or the `budget` spent.
    pub(crate) fn replace(&self, text: &str, budget: &Budget) -> Result<String, Fail> {
        let mut out = String::with_capacity(text.len().min(MAX_RESULT));
        let mut pos = 0;
        let mut retry = false;
        // `\Q` without its `\E` goes on into the next match's replacement.
        let mut literal = false;
        loop {
            if out.len() > MAX_RESULT {
                return Err(Fail::TooLarge);
            }
            let Some(found) = self.search(text, pos, retry, budget)? else {
                // No non-empty match where the empty one was: one
                // character on, then search again.
                let next = text[pos..].chars().next().filter(|_| retry);
                let Some(c) = next else { break };
                out.push(c);
                pos += c.len_utf8();
                retry = false;
                continue;
            };
            // A match never starts before the text already copied.
            out.push_str(&text[pos..found.start.max(pos)]);
            let mut writer = Writer {
                rep: &self.replace,
                re: &self.re,
                text,
                start: found.start,
                end: found.end,
                caps: found.caps.as_ref(),
                to: ToCase::Keep,
                single: false,
                literal,
                out,
                full: false,
            };
            let written = writer.write(0, self.replace.len(), 0);
            if writer.full {
                return Err(Fail::TooLarge);
            }
            written?;
            literal = writer.literal;
            out = writer.out;
            pos = found.end;
            if !self.global {
                break;
            }
            retry = found.start == found.end;
        }
        out.push_str(&text[pos..]);
        if out.len() > MAX_RESULT {
            return Err(Fail::TooLarge);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    /// `replace` on `text`, globally unless `once`.
    fn sub(pattern: &str, with: &str, text: &str) -> Result<String, String> {
        let budget = Budget::new(MAX_WORK);
        compile(&chars(pattern), &chars(with), true)?
            .replace(text, &budget)
            .map_err(|fail| match fail {
                Fail::Reason(why) => why,
                other => format!("{other:?}"),
            })
    }

    #[test]
    fn classes_are_pcre2s_ascii_ones() {
        assert_eq!(
            translate(&chars(r"\d\D\w\W\s\S")),
            "[0-9][^0-9][0-9A-Za-z_][^0-9A-Za-z_][\\t\\n\\x0B\\x0C\\r ][^\\t\\n\\x0B\\x0C\\r ]"
        );
        assert_eq!(translate(&chars(r"[\d_\w]")), "[0-9_0-9A-Za-z_]");
        assert_eq!(translate(&chars(r"[^\W]")), "[^[^0-9A-Za-z_]]");
        assert_eq!(
            translate(&chars(r"[]\d]")),
            "[]0-9]",
            "a ] first is a literal one"
        );
        assert_eq!(translate(&chars(r"[^]x]\d")), "[^]x][0-9]");
        assert_eq!(translate(&chars(r"\e\a\.")), r"\x1B\x07\.");
        assert_eq!(
            translate(&chars("x\\")),
            "x\\",
            "a trailing backslash stays for the engine"
        );
        assert_eq!(
            sub(r"\d", "#", "a١2").unwrap(),
            "a١#",
            "an Arabic-Indic digit isn't \\d"
        );
        assert_eq!(sub(r"\w+", "w", "été x").unwrap(), "éwé w");
        assert_eq!(sub(r"\h", "_", "a\u{3000}b c").unwrap(), "a_b_c");
        assert_eq!(sub(r"\H", "_", "a b").unwrap(), "_ _");
        assert_eq!(sub(r"\v", "|", "a\u{2028}b").unwrap(), "a|b");
        assert_eq!(sub(r"\V", "-", "a\u{2028}").unwrap(), "-\u{2028}");
    }

    #[test]
    fn word_boundaries_are_ascii() {
        assert_eq!(sub(r"\b", "|", "ab é").unwrap(), "|ab| é");
        assert_eq!(sub(r"\B", "_", "abc").unwrap(), "a_b_c");
    }

    /// A result of exactly [`MAX_RESULT`] bytes is kept, one byte more
    /// fails (boxes spec, "Limits"): the text before the match copied, then
    /// written again by `` $` ``.
    #[test]
    fn a_result_may_reach_max_result_but_not_pass_it() {
        let half = MAX_RESULT / 2;
        let text = format!("{}a", "b".repeat(half));
        assert_eq!(sub("a", "$`", &text).map(|r| r.len()), Ok(MAX_RESULT));
        let text = format!("{}a", "b".repeat(half + 1));
        assert_eq!(sub("a", "$`", &text), Err("TooLarge".to_owned()));
    }

    #[test]
    fn replacements_in_extended_syntax() {
        assert_eq!(
            sub(
                "(a)(b)?",
                "[$1|${2:-none}|${2:+set:unset}|${1:+one}|${2:+two}]",
                "ac"
            )
            .unwrap(),
            "[a|none|unset|one|]c"
        );
        assert_eq!(
            sub("(?<w>[a-z]+)", "$w-${w}-$<w>", "ab").unwrap(),
            "ab-ab-ab"
        );
        assert_eq!(sub("b", "[$&|$`|$'|$_]", "abc").unwrap(), "a[b|a|c|abc]c");
        assert_eq!(
            sub("(a)", r"\1\g<1>\g<0>$*MARK${*MARK}", "a").unwrap(),
            "aaa"
        );
        assert_eq!(
            sub(
                "x",
                r"\x41\x{263a}\x\t\n\r\f\a\e\b\v\$\\\cA\o{101}\101\0",
                "x"
            )
            .unwrap(),
            "A\u{263a}\0\t\n\r\u{c}\u{7}\u{1b}\u{8}\u{b}$\\\u{1}AA\0"
        );
        assert_eq!(
            sub("x", r"\Q$1\E$0\Qa", "xx").unwrap(),
            "$1xa\\Q$1xa",
            "\\Q goes on to the next match"
        );
        assert_eq!(
            sub(
                "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)",
                r"\11-\10-\12",
                "abcdefghijk"
            )
            .unwrap(),
            "k-j-\n"
        );
    }

    #[test]
    fn case_forcing_as_pcre2_10_46() {
        assert_eq!(
            sub("ab", r"\u$0 \U$0\E \l\U$0 \Lx\Ey", "ab").unwrap(),
            "Ab AB aB xy"
        );
        assert_eq!(
            sub("(\\w+) (\\w+)", r"\U\l$1\E \u\L$2 \L\u$1", "aB cD").unwrap(),
            "aB Cd AB"
        );
        assert_eq!(
            sub("ab", r"\u", "ab").unwrap(),
            "",
            "forcing with nothing after it"
        );
        assert_eq!(
            sub("ab", r"\l\U", "ab").unwrap(),
            "",
            "\\l\\U at the end isn't one"
        );
        assert_eq!(
            sub("é", r"\U$0", "é").unwrap(),
            "é",
            "case forcing is ASCII"
        );
        assert_eq!(sub("a", "$$", "a").unwrap(), "$");
    }

    #[test]
    fn replacement_faults_are_pcre2s() {
        let fault = |with: &str| sub("(a)", with, "a").unwrap_err();
        assert_eq!(fault("$2"), UNKNOWN);
        assert_eq!(fault("$12"), UNKNOWN);
        assert_eq!(fault("${x}"), UNKNOWN);
        assert_eq!(fault("$<1>"), UNKNOWN);
        assert_eq!(fault(r"\g<x>"), UNKNOWN);
        assert_eq!(fault("$"), BAD_REPLACEMENT);
        assert_eq!(fault("${}"), BAD_REPLACEMENT);
        assert_eq!(fault("$<"), BAD_REPLACEMENT);
        assert_eq!(fault("$<w"), BAD_REPLACEMENT);
        assert_eq!(fault("${*X}"), BAD_REPLACEMENT);
        assert_eq!(fault("${*MARK"), UNCLOSED);
        assert_eq!(fault("${1"), UNCLOSED);
        assert_eq!(fault("${1:x}"), BAD_SUBSTITUTION);
        assert_eq!(fault("${1:-x"), UNCLOSED);
        assert_eq!(fault("${1:+a:b"), UNCLOSED);
        assert_eq!(fault("\\"), BAD_ESCAPE);
        assert_eq!(fault(r"\k"), BAD_ESCAPE);
        assert_eq!(fault(r"\d"), BAD_ESCAPE);
        assert_eq!(fault(r"\c"), BAD_ESCAPE);
        assert_eq!(fault(r"\g1"), BAD_ESCAPE);
        assert_eq!(fault(r"\g<>"), BAD_ESCAPE);
        assert_eq!(fault(r"\g<1x>"), BAD_ESCAPE);
        assert_eq!(
            fault(r"${1:+\g<x>:y}"),
            UNKNOWN,
            "a name is looked up where it's used"
        );
        assert_eq!(fault(r"\x{41"), BAD_ESCAPE);
        assert_eq!(fault(r"\x{zz}"), BAD_ESCAPE);
        assert_eq!(fault(r"\o{9}"), BAD_ESCAPE);
        assert_eq!(
            fault(r"${1:+\k:x}"),
            BAD_ESCAPE,
            "an escape in a text is checked where it ends"
        );
        assert_eq!(sub("(x)?a", "$1", "a").unwrap_err(), UNSET);
        assert_eq!(sub("(x)?a", r"\1", "a").unwrap_err(), UNSET);
        // A replacement's fault shows only when something matches.
        assert_eq!(sub("z", r"\k", "a").unwrap(), "a");
        let deep = format!("{}x{}", "${1:+".repeat(12), "}".repeat(12));
        assert_eq!(fault(&deep), BAD_REPLACEMENT, "ten nested texts at most");
    }

    #[test]
    fn empty_matches_step_on_as_pcre2_does() {
        assert_eq!(sub("x*", "-", "abc").unwrap(), "-a-b-c-");
        assert_eq!(sub("x*", "-", "xab").unwrap(), "--a-b-");
        assert_eq!(sub("a??", "<$0>", "ab").unwrap(), "<><a><>b<>");
        assert_eq!(
            sub("^", ">", "ab").unwrap(),
            ">ab",
            "an anchor can't match again"
        );
        assert_eq!(sub("", "-", "é").unwrap(), "-é-");
    }

    #[test]
    fn once_replaces_the_first_match() {
        let rule = compile(&chars("o"), &chars("0"), false).unwrap();
        assert_eq!(rule.replace("foo", &Budget::new(MAX_WORK)).unwrap(), "f0o");
    }

    #[test]
    fn engine_faults() {
        assert!(
            compile(&chars("(a"), &chars(""), true)
                .unwrap_err()
                .contains("Opening parenthesis")
        );
        let slow = sub(r"^(a|a)+\1b", "x", &"a".repeat(40)).unwrap_err();
        assert!(slow.contains("backtracking"), "{slow}");
    }
}
