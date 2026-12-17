//! The text model: boxes' `bxstr_t`, its widths and its escape sequences.
//!
//! Ported from boxes 2.3.2's `src/bxstring.c`, `src/unicode.c` and
//! `src/tools.c` (Copyright (c) 1999-2026 Thomas Jensen and the boxes
//! contributors, GPL-3.0-only). The strings hold Unicode scalar values, as
//! boxes' UTF-32 strings do; every index below counts them, never bytes.

use std::sync::OnceLock;

use regex_syntax::hir::{Class, HirKind};
use unicode_width::UnicodeWidthChar as _;

/// unicode.c: `char_esc`.
pub(crate) const ESC: char = '\u{1b}';
/// unicode.c: `VARIATION_SELECTOR_16`.
const VS16: char = '\u{fe0f}';
/// unicode.c: `ZERO_WIDTH_JOINER`.
const ZWJ: char = '\u{200d}';
/// unicode.c: `COMBINING_ENCLOSING_KEYCAP`.
const KEYCAP: char = '\u{20e3}';

/// libunistring's `uc_is_blank`: TAB and the space separators (`Zs`)
/// but the no-break ones.
pub(crate) fn uc_is_blank(c: char) -> bool {
    matches!(
        c,
        '\t' | ' '
            | '\u{1680}'
            | '\u{2000}'..='\u{2006}'
            | '\u{2008}'..='\u{200a}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// unicode.c: `is_blank`, TAB or `uc_is_blank`.
pub(crate) fn is_blank(c: char) -> bool {
    c == '\t' || uc_is_blank(c)
}

/// unicode.c: `is_allowed_anywhere`: no control character (libunistring's
/// `uc_is_cntrl`, the `Cc` category, as `char::is_control`) but TAB, CR,
/// LF and ESC.
pub(crate) fn is_allowed_anywhere(c: char) -> bool {
    !c.is_control() || matches!(c, '\t' | '\r' | '\n' | ESC)
}

/// unicode.c: `is_allowed_in_shape`.
pub(crate) fn is_allowed_in_shape(c: char) -> bool {
    is_allowed_anywhere(c) && c != '\r' && c != '\n'
}

/// unicode.c: `is_allowed_in_filename` and `is_allowed_in_kv_string`.
pub(crate) fn is_allowed_in_value(c: char) -> bool {
    is_allowed_anywhere(c) && !matches!(c, '\r' | '\n' | ESC)
}

/// unicode.c: `is_ascii_printable`.
fn is_ascii_printable(c: char) -> bool {
    matches!(c, ' '..='~')
}

/// The emoji properties unicode.c asks libunistring for, from
/// regex-syntax's Unicode tables: Unicode 16.0.0 (its
/// `unicode_tables/property_bool.rs`), as libunistring 1.3's
/// (`_libunistring_unicode_version` on 26.04). Why not `icu_properties`,
/// already in the tree: its 2.4 data is Unicode 18.0.0, so a character
/// assigned since would take a property boxes on 26.04 doesn't give it.
struct Tables {
    emoji: Vec<(char, char)>,
    presentation: Vec<(char, char)>,
    pictographic: Vec<(char, char)>,
    modifier_base: Vec<(char, char)>,
    modifier: Vec<(char, char)>,
}

/// The ranges of one Unicode property, through regex-syntax's parser.
/// <https://docs.rs/regex-syntax/0.8.11/regex_syntax/hir/struct.ClassUnicode.html>
///
/// # Panics
/// A property name regex-syntax doesn't know: the names are fixed here, so
/// that is a mistake in this file (a test parses each).
fn ranges(property: &str) -> Vec<(char, char)> {
    let parsed = regex_syntax::Parser::new().parse(&format!("\\p{{{property}}}"));
    match parsed.map(regex_syntax::hir::Hir::into_kind) {
        Ok(HirKind::Class(Class::Unicode(class))) => class
            .ranges()
            .iter()
            .map(|r| (r.start(), r.end()))
            .collect(),
        other => panic!("\\p{{{property}}} isn't a Unicode class in regex-syntax: {other:?}"),
    }
}

fn emoji() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        emoji: ranges("Emoji"),
        presentation: ranges("Emoji_Presentation"),
        pictographic: ranges("Extended_Pictographic"),
        modifier_base: ranges("Emoji_Modifier_Base"),
        modifier: ranges("Emoji_Modifier"),
    })
}

fn has(table: &[(char, char)], c: char) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// libunistring's `uc_width` in a UTF-8 locale, as boxes bounds it
/// (`BMAX(0, ...)`: a control character counts 0).
fn uc_width(c: char) -> usize {
    if is_ascii_printable(c) {
        1
    } else {
        c.width().unwrap_or(0)
    }
}

/// The character at `i` of `s`, or NUL past its end (C's terminator).
fn at(s: &[char], i: usize) -> char {
    s.get(i).copied().unwrap_or('\0')
}

/// unicode.c: `is_keycap_base`.
fn is_keycap_base(c: char) -> bool {
    matches!(c, '#' | '*' | '0'..='9')
}

/// unicode.c: `emoji_atom_length`.
fn emoji_atom_length(s: &[char]) -> usize {
    let t = emoji();
    let base = at(s, 0);
    if !has(&t.emoji, base) || !has(&t.pictographic, base) {
        return 0;
    }
    let mut len = 1;
    if at(s, len) == VS16 {
        len += 1;
    }
    if at(s, len) != '\0' && has(&t.modifier_base, base) && has(&t.modifier, at(s, len)) {
        len += 1;
    }
    len
}

/// unicode.c: `emoji_zwj_sequence_length`.
fn emoji_zwj_sequence_length(s: &[char]) -> usize {
    let mut result = emoji_atom_length(s);
    if result == 0 {
        return 0;
    }
    let mut joined = false;
    while at(s, result) == ZWJ {
        let len = emoji_atom_length(s.get(result + 1..).unwrap_or_default());
        if len == 0 {
            break;
        }
        result += len + 1;
        joined = true;
    }
    if joined { result } else { 0 }
}

/// unicode.c: `keycap_sequence_length`.
fn keycap_sequence_length(s: &[char]) -> usize {
    if !is_keycap_base(at(s, 0)) {
        0
    } else if at(s, 1) == KEYCAP {
        2
    } else if at(s, 1) == VS16 && at(s, 2) == KEYCAP {
        3
    } else {
        0
    }
}

/// unicode.c: `emoji_modifier_sequence_length`.
fn emoji_modifier_sequence_length(s: &[char]) -> usize {
    let t = emoji();
    if !has(&t.modifier_base, at(s, 0)) {
        return 0;
    }
    let mut len = 1;
    if at(s, len) == VS16 {
        len += 1;
    }
    if at(s, len) != '\0' && has(&t.modifier, at(s, len)) {
        len + 1
    } else {
        0
    }
}

/// unicode.c: `u32_width_with_emoji`: the columns of the character that
/// starts `s`, where `remaining` carries the rest of a sequence already
/// counted (boxes 2.3.2's emoji rules on top of `uc_width`).
///
/// Why not `UnicodeWidthStr::width`: its sequence rules aren't boxes'
/// (a text-presentation sequence is 1 there, a keycap takes its base's
/// width here, a ZWJ sequence counts here whether or not it is fully
/// qualified), and boxes counts per character, with the rest of a
/// sequence 0 even across escape sequences.
fn width_with_emoji(s: &[char], remaining: &mut usize) -> usize {
    if *remaining > 0 {
        *remaining -= 1;
        return 0;
    }
    // No ASCII character (except keycap bases before VS16/KEYCAP) and no
    // Box Drawing or Block Element (U+2500..=U+259F, ubiquitous in .tlf
    // banners) starts an emoji sequence.
    if (s[0].is_ascii() && !(is_keycap_base(s[0]) && matches!(at(s, 1), VS16 | KEYCAP)))
        || matches!(s[0], '\u{2500}'..='\u{259f}')
    {
        return uc_width(s[0]);
    }
    sequence_width(s, remaining)
}

/// [`width_with_emoji`]'s sequence rules, for the character that starts
/// `s` when no sequence counted before goes on there.
fn sequence_width(s: &[char], remaining: &mut usize) -> usize {
    let zwj = emoji_zwj_sequence_length(s);
    if zwj > 0 {
        *remaining = zwj - 1;
        return 2;
    }
    let keycap = keycap_sequence_length(s);
    if keycap > 0 {
        *remaining = keycap - 1;
        return uc_width(s[0]);
    }
    let mut len = emoji_modifier_sequence_length(s);
    if len == 0 && at(s, 1) == VS16 {
        let t = emoji();
        // is_valid_vs16_base
        let base = s[0];
        if !is_keycap_base(base) && has(&t.emoji, base) && !has(&t.presentation, base) {
            len = 2;
        }
    }
    if len > 0 {
        *remaining = len - 1;
        return 2;
    }
    uc_width(s[0])
}

/// unicode.c: `advance_next32`: the index after the visible character or
/// the escape sequence that starts at `i`, and how many invisible
/// characters that step passed (0 for a visible one).
///
/// Why not anstyle-parse: boxes' stepping has quirks a terminal parser
/// doesn't share, and boxes' widths and cuts follow them: `ESC (` opens a
/// sequence as `ESC [` does, an ESC before anything else takes that
/// character with it but counts one, and a sequence ends at any byte from
/// `@` to `~`.
pub(crate) fn advance_next(s: &[char], i: usize) -> (usize, usize) {
    if i >= s.len() {
        return (i, 0);
    }
    let mut ansipos = 0;
    let mut invis = 0;
    let mut j = i;
    while j < s.len() {
        let c = s[j];
        j += 1;
        if ansipos == 0 && c == ESC {
            invis += 1;
            ansipos = 1;
        } else if ansipos == 1 && (c == '[' || c == '(') {
            invis += 1;
            ansipos = 2;
        } else if ansipos == 1 && ('\u{40}'..='\u{5f}').contains(&c) {
            invis += 1;
            break;
        } else if ansipos == 2 {
            invis += 1;
            if ('\u{40}'..='\u{7e}').contains(&c) {
                break;
            }
        } else {
            break;
        }
    }
    (j, invis)
}

/// tools.c: `is_csi_reset`: whether the escape sequence at the start of
/// `s` resets the colours (`ESC[0m`, `ESC[m`, `ESC[39m`, ...).
fn is_csi_reset(s: &[char]) -> bool {
    let mut k = 0;
    let mut pos = 0;
    while k < s.len() {
        let c = s[k];
        k += 1;
        match pos {
            0 if c != ESC => return false,
            1 if c != '[' && c != '(' => return false,
            2 if c != '0' => {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    return true;
                }
                let next = at(s, k);
                if matches!((c, next), ('1', '0') | ('3' | '4' | '5', '9') | ('7', '5')) {
                    k += 1;
                } else {
                    return false;
                }
            }
            0..=2 => {}
            _ => return ('\u{40}'..='\u{7e}').contains(&c),
        }
        pos += 1;
    }
    false
}

/// bxstring.h: `bxstr_t`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BxStr {
    /// The characters, escape sequences included.
    pub(crate) mem: Vec<char>,
    /// The ASCII rendition (`ascii`): each column of a visible character
    /// as itself, a blank or `x`.
    pub(crate) ascii: String,
    pub(crate) num_columns: usize,
    /// Columns of leading blanks.
    pub(crate) indent: usize,
    /// Trailing blank characters.
    pub(crate) trailing: usize,
    pub(crate) num_invisible: usize,
    /// `visible_char`: where each visible character is (boxes' counter,
    /// which an unusual escape sequence can put out of step with `mem`, as
    /// boxes does).
    visible: Vec<usize>,
    /// `first_char`: where each visible character starts, with the colour
    /// sequence before it.
    first: Vec<usize>,
    /// The entry both lists hold after their last character: the end.
    end: usize,
}

impl BxStr {
    /// bxstring.c: `bxs_from_unicode`.
    ///
    /// # Errors
    /// The first character boxes refuses (a control character other than
    /// TAB, CR, LF and ESC).
    pub(crate) fn new(mem: Vec<char>) -> Result<Self, char> {
        Self::analyse::<true>(mem)
    }

    /// [`BxStr::new`]; without `MEASURE`, the columns aren't measured:
    /// `ascii` stays empty, and `num_columns` and `indent` count a column
    /// for each visible character. Every other field is `new`'s.
    fn analyse<const MEASURE: bool>(mem: Vec<char>) -> Result<Self, char> {
        let n = mem.len();
        let mut r = Self {
            mem,
            ascii: if MEASURE {
                String::with_capacity(n)
            } else {
                String::new()
            },
            visible: Vec::with_capacity(n),
            first: Vec::with_capacity(n),
            ..Self::default()
        };
        let mut indent_active = true;
        let mut blank_streak = 0;
        let mut emoji_remaining = 0;
        let mut first_candidate: Option<usize> = None;
        let mut non_blank = false;
        let mut idx = 0;
        let mut rest = 0;
        while rest < r.mem.len() {
            let c = r.mem[rest];
            if !is_allowed_anywhere(c) {
                return Err(c);
            } else if c == ESC {
                first_candidate = if is_csi_reset(&r.mem[rest..]) {
                    None
                } else {
                    Some(idx)
                };
            } else {
                let cols = if MEASURE {
                    if c == '\t' {
                        1
                    } else {
                        width_with_emoji(&r.mem[rest..], &mut emoji_remaining)
                    }
                } else {
                    1
                };
                if MEASURE {
                    let fill = if is_ascii_printable(c) {
                        c
                    } else if uc_is_blank(c) {
                        ' '
                    } else {
                        'x'
                    };
                    r.ascii.extend(std::iter::repeat_n(fill, cols));
                }
                if is_blank(c) {
                    if indent_active {
                        r.indent += cols;
                    }
                    blank_streak += 1;
                }
                r.num_columns += cols;
                r.visible.push(idx);
                r.first.push(first_candidate.take().unwrap_or(idx));
            }
            if !is_blank(c) && c != ESC {
                indent_active = false;
                blank_streak = 0;
                non_blank = true;
            }
            // advance_next32: one step for a visible character.
            let (next, invis) = if c == ESC {
                advance_next(&r.mem, rest)
            } else {
                (rest + 1, 0)
            };
            rest = next;
            if invis == 0 {
                idx += 1;
            } else {
                r.num_invisible += invis;
                idx += invis;
            }
        }
        r.end = idx;
        r.trailing = if non_blank { blank_streak } else { 0 };
        Ok(r)
    }

    /// The character [`BxStr::new`] refuses `mem` for, if any, found as it
    /// finds it: the first not allowed anywhere, stepping over escape
    /// sequences.
    pub(crate) fn refused(mem: &[char]) -> Option<char> {
        let mut rest = 0;
        while rest < mem.len() {
            let c = mem[rest];
            if !is_allowed_anywhere(c) {
                return Some(c);
            }
            rest = if c == ESC {
                advance_next(mem, rest).0
            } else {
                rest + 1
            };
        }
        None
    }

    /// `bxs_from_ascii` for a string boxes builds itself (spaces).
    pub(crate) fn spaces(n: usize) -> Self {
        Self {
            mem: vec![' '; n],
            ascii: " ".repeat(n),
            num_columns: n,
            indent: n,
            trailing: n,
            num_invisible: 0,
            visible: (0..n).collect(),
            first: (0..n).collect(),
            end: n,
        }
    }

    /// `bxs_new_empty_string`.
    pub(crate) fn empty() -> Self {
        Self::spaces(0)
    }

    /// `num_chars_visible`.
    pub(crate) fn num_visible(&self) -> usize {
        self.visible.len()
    }

    /// `first_char[i]`, the end past the last character.
    fn first_at(&self, i: usize) -> usize {
        self.first.get(i).copied().unwrap_or(self.end)
    }

    /// The visible character `i` (boxes' `memory[visible_char[i]]`).
    fn visible_char(&self, i: usize) -> char {
        at(&self.mem, self.visible[i])
    }

    /// The characters from `first_char[i]` to the end (or to `end`).
    fn slice_from(&self, i: usize, end: usize) -> Vec<char> {
        let start = self.first_at(i).min(self.mem.len());
        let end = end.clamp(start, self.mem.len());
        self.mem[start..end].to_vec()
    }

    /// Rebuilds from characters this string already held, so none is
    /// refused.
    fn rebuilt(mem: Vec<char>) -> Self {
        Self::new(mem).unwrap_or_default()
    }

    /// bxstring.c: `bxs_cut_front`: without the first `n` visible
    /// characters.
    pub(crate) fn cut_front(&self, n: usize) -> Self {
        if n >= self.num_visible() {
            return Self::empty();
        }
        if n == 0 {
            return self.clone();
        }
        Self::rebuilt(self.slice_from(n, self.mem.len()))
    }

    /// The bytes the string shows at least wherever it's written: its
    /// visible characters up to the last one that isn't blank.
    pub(crate) fn shown_len(&self) -> usize {
        let shown = self.num_visible() - self.trailing;
        (0..shown).map(|i| self.visible_char(i).len_utf8()).sum()
    }

    /// bxstring.c: `bxs_rtrim`: without the trailing blanks.
    pub(crate) fn rtrim(&self) -> Self {
        if self.trailing == 0 {
            return self.clone();
        }
        Self::rebuilt(self.mem[..self.trailing_start()].to_vec())
    }

    /// Where the trailing blanks start in `mem`, with the colour sequence
    /// before the first of them.
    fn trailing_start(&self) -> usize {
        self.first_at(self.num_visible() - self.trailing)
            .min(self.mem.len())
    }

    /// bxstring.c: `bxs_trim`: without the leading and trailing blanks.
    pub(crate) fn trim(&self) -> Self {
        if self.indent == 0 && self.trailing == 0 {
            return self.clone();
        }
        if self.indent + self.trailing == self.num_visible() {
            return Self::empty();
        }
        // boxes indexes the characters by the indent's columns, as here.
        let end = self
            .first_at(self.num_visible() - self.trailing)
            .min(self.mem.len());
        let start = if self.indent <= self.num_visible() {
            self.first_at(self.indent)
        } else {
            end
        };
        Self::rebuilt(self.mem[start.min(end)..end].to_vec())
    }

    /// bxstring.c: `bxs_strchr`: the visible index of `c` from `start`.
    pub(crate) fn find_visible(&self, c: char, start: usize) -> Option<usize> {
        (start..self.num_visible()).find(|&i| self.visible_char(i) == c)
    }

    /// bxstring.c: `bxs_trimdup`: visible characters `start..end`, without
    /// the blanks around them.
    pub(crate) fn trimdup(&self, mut start: usize, mut end: usize) -> Self {
        while start < end && uc_is_blank(self.visible_char(start)) {
            start += 1;
        }
        while start < end && uc_is_blank(self.visible_char(end - 1)) {
            end -= 1;
        }
        let stop = if end < self.num_visible() {
            self.first_at(end)
        } else {
            self.mem.len()
        };
        Self::rebuilt(self.slice_from(start, stop))
    }

    /// bxstring.c: `bxs_to_output`: escape sequences kept only with
    /// colour (boxes' `--color`); then UTF-8.
    pub(crate) fn output(&self, colour: bool, out: &mut String) {
        if colour || self.num_invisible == 0 {
            out.extend(self.mem.iter());
        } else {
            out.extend((0..self.num_visible()).map(|i| self.visible_char(i)));
        }
    }

    /// `bxs_from_unicode`, `bxs_rtrim` and `bxs_to_output` on a line boxes
    /// built: the line without its trailing blanks (nothing for one
    /// `bxs_from_unicode` would refuse). None of the three reads the
    /// columns, so they aren't measured.
    pub(crate) fn output_trimmed(mem: Vec<char>, colour: bool, out: &mut String) {
        let Ok(line) = Self::analyse::<false>(mem) else {
            return;
        };
        if line.trailing == 0 {
            line.output(colour, out);
            return;
        }
        let end = line.trailing_start();
        let mut mem = line.mem;
        mem.truncate(end);
        if let Ok(trimmed) = Self::analyse::<false>(mem) {
            trimmed.output(colour, out);
        }
    }

    /// `bxs_to_output` as a new string.
    pub(crate) fn to_output(&self, colour: bool) -> String {
        let mut out = String::new();
        self.output(colour, &mut out);
        out
    }
}

/// tools.c: `btrim32`: the length without trailing white space, keeping
/// one escape sequence after the last character.
pub(crate) fn btrim_len(text: &[char]) -> usize {
    let mut last: Option<usize> = None;
    let mut rest = 0;
    while rest < text.len() {
        let c = text[rest];
        // uc_is_c_whitespace, uc_is_property_white_space and
        // uc_is_property_bidi_whitespace: together the White_Space
        // property.
        if c != ESC && !c.is_whitespace() {
            last = Some(rest);
        }
        rest = advance_next(text, rest).0;
    }
    match last {
        None => 0,
        Some(l) if at(text, l + 1) == ESC => l + 1 + advance_next(text, l + 1).1,
        Some(l) => l + 1,
    }
}

/// tools.c: `expand_tabs_into` for `-t 8e`: tabs to spaces, the line cut
/// at `LINE_MAX_BYTES - 12` characters as boxes cuts it.
pub(crate) fn expand_tabs(s: &[char]) -> Vec<char> {
    const TABSTOP: usize = 8;
    const MAX: usize = 16_382 - 12;
    let mut out = Vec::with_capacity(s.len());
    for &c in s {
        if out.len() >= MAX {
            break;
        }
        if c == '\t' {
            out.extend(std::iter::repeat_n(' ', TABSTOP - out.len() % TABSTOP));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(s: &str) -> BxStr {
        BxStr::new(s.chars().collect()).unwrap()
    }

    #[test]
    fn plain_text_counts_columns_indent_and_trailing_blanks() {
        let s = bx("  ab  ");
        assert_eq!(
            (s.num_columns, s.indent, s.trailing, s.num_visible()),
            (6, 2, 2, 6)
        );
        assert_eq!(s.ascii, "  ab  ");
        assert_eq!(bx("   ").trailing, 0, "an all-blank string has no trailing");
    }

    #[test]
    fn wide_and_zero_width_characters() {
        assert_eq!(bx("日本").num_columns, 4);
        assert_eq!(bx("日本").ascii, "xxxx");
        assert_eq!(bx("e\u{301}").num_columns, 1, "a combining mark is 0");
        assert_eq!(bx("a\rb").num_columns, 2, "CR counts 0");
        assert_eq!(bx("\t").num_columns, 1, "a tab counts 1");
        assert_eq!(bx("\t").ascii, " ");
    }

    #[test]
    fn every_emoji_property_has_its_table() {
        for property in [
            "Emoji",
            "Emoji_Presentation",
            "Extended_Pictographic",
            "Emoji_Modifier_Base",
            "Emoji_Modifier",
        ] {
            assert!(!ranges(property).is_empty(), "{property}");
        }
        let t = emoji();
        assert!(has(&t.emoji, '#') && has(&t.presentation, '\u{1f600}'));
        assert!(has(&t.pictographic, '\u{2764}') && has(&t.modifier, '\u{1f3fb}'));
        assert!(has(&t.modifier_base, '\u{1f44d}'));
    }

    #[test]
    #[should_panic(expected = "isn't a Unicode class")]
    fn an_unknown_property_is_a_mistake_here() {
        let _ = ranges("No_Such_Property");
    }

    #[test]
    fn emoji_sequences_follow_boxes_232() {
        // A variation selector after a text-default emoji: 2 columns.
        assert_eq!(bx("\u{2764}\u{fe0f}").num_columns, 2);
        assert_eq!(bx("\u{2764}").num_columns, 1);
        // A ZWJ before what isn't an emoji ends the sequence.
        assert_eq!(bx("\u{1f468}\u{200d}x").num_columns, 3);
        // A ZWJ sequence: 2 in all.
        assert_eq!(
            bx("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}").num_columns,
            2
        );
        // A modifier sequence: 2.
        assert_eq!(bx("\u{1f44d}\u{1f3fd}").num_columns, 2);
        // A keycap: its base's width.
        assert_eq!(bx("1\u{fe0f}\u{20e3}").num_columns, 1);
        assert_eq!(bx("#\u{20e3}").num_columns, 1);
        // A keycap base with a lone VS16 isn't a valid VS16 base.
        assert_eq!(bx("1\u{fe0f}").num_columns, 1);
        // An emoji-presentation character keeps its own width.
        assert_eq!(bx("\u{1f600}\u{fe0f}").num_columns, 2);
        // A modifier base with VS16 and a modifier.
        assert_eq!(bx("\u{270c}\u{fe0f}\u{1f3fb}").num_columns, 2);
        assert_eq!(bx("x\u{1f3fb}").num_columns, 3, "a modifier alone is wide");
    }

    #[test]
    fn a_tab_doesnt_count_down_an_emoji_sequence() {
        // boxes asks for no width at a TAB, so the sequence's remaining
        // count carries over it.
        let s = bx("\u{1f44d}\u{1f3fd}\tz");
        assert_eq!(s.num_columns, 4);
    }

    #[test]
    fn escape_sequences_are_invisible() {
        let s = bx("\x1b[31mred\x1b[0m");
        assert_eq!((s.num_columns, s.num_visible(), s.num_invisible), (3, 3, 9));
        assert_eq!(s.to_output(false), "red");
        assert_eq!(s.to_output(true), "\x1b[31mred\x1b[0m");
        assert_eq!(s.first[0], 0, "a colour belongs to the character after it");
        let reset = bx("\x1b[0mx");
        assert_eq!(reset.first[0], 4, "a reset doesn't");
    }

    #[test]
    fn two_character_and_odd_escapes() {
        let s = bx("a\x1bMb");
        assert_eq!((s.num_columns, s.num_invisible), (2, 2));
        // ESC followed by a lower-case letter: boxes steps over both but
        // counts one, so its counter falls behind.
        let odd = bx("\x1bxa");
        assert_eq!((odd.num_visible(), odd.num_invisible), (1, 1));
        assert_eq!((odd.visible.clone(), odd.end), (vec![1], 2));
    }

    #[test]
    fn the_refused_characters_are_cc_but_four() {
        let refused: Vec<char> = (0..=0x10_ffff)
            .filter_map(char::from_u32)
            .filter(|&c| !is_allowed_anywhere(c))
            .collect();
        let cc: Vec<char> = ('\0'..='\u{1f}')
            .chain('\u{7f}'..='\u{9f}')
            .filter(|&c| !matches!(c, '\t' | '\r' | '\n' | ESC))
            .collect();
        assert_eq!(refused, cc);
    }

    #[test]
    fn control_characters_are_refused() {
        assert_eq!(BxStr::new(vec!['a', '\u{1}']), Err('\u{1}'));
        assert_eq!(BxStr::new(vec!['\u{85}']), Err('\u{85}'));
        assert!(BxStr::new(vec!['\t', '\r', '\n', ESC]).is_ok());
    }

    #[test]
    fn csi_resets() {
        let reset = |s: &str| is_csi_reset(&s.chars().collect::<Vec<_>>());
        assert!(reset("\x1b[0m"));
        assert!(reset("\x1b[m"));
        assert!(reset("\x1b[39m"));
        assert!(reset("\x1b[49m"));
        assert!(reset("\x1b[59m"));
        assert!(reset("\x1b[10m"));
        assert!(reset("\x1b[75m"));
        assert!(reset("\x1b(0m"));
        assert!(!reset("\x1b[1m"));
        assert!(!reset("\x1b[00m"));
        assert!(!reset("x[0m"));
        assert!(!reset("\x1bx0m"));
        assert!(!reset("\x1b[0"));
    }

    #[test]
    fn cutting_and_trimming_keep_colours() {
        let s = bx("  \x1b[1mab  ");
        assert_eq!(s.cut_front(2).mem.iter().collect::<String>(), "\x1b[1mab  ");
        assert_eq!(s.cut_front(0), s);
        assert_eq!(s.cut_front(9).mem, Vec::<char>::new());
        assert_eq!(s.rtrim().mem.iter().collect::<String>(), "  \x1b[1mab");
        assert_eq!(s.trim().mem.iter().collect::<String>(), "\x1b[1mab");
        assert_eq!(bx("ab").rtrim(), bx("ab"));
        assert_eq!(bx("ab").trim(), bx("ab"));
        assert_eq!(bx("   ").trim().mem, Vec::<char>::new());
    }

    #[test]
    fn lookups() {
        let s = bx("a, b ,c");
        assert_eq!(s.find_visible(',', 0), Some(1));
        assert_eq!(s.find_visible(',', 2), Some(5));
        assert_eq!(s.find_visible(',', 6), None);
        assert_eq!(s.trimdup(2, 5).mem.iter().collect::<String>(), "b");
        assert_eq!(s.trimdup(6, 7).mem.iter().collect::<String>(), "c");
    }

    #[test]
    fn shown_length_leaves_out_escapes_and_trailing_blanks() {
        assert_eq!(bx("\x1b[1m\u{e9}x\x1b[0m  ").shown_len(), 3);
        assert_eq!(
            bx("   ").shown_len(),
            3,
            "an all-blank string has no trailing"
        );
        assert_eq!(bx("").shown_len(), 0);
    }

    #[test]
    fn spaces_are_a_plain_string() {
        // bxs_from_ascii counts all-blank trailing, bxs_from_unicode doesn't.
        assert_eq!(BxStr::spaces(3).trailing, 3);
        assert_eq!(BxStr::spaces(3).mem, bx("   ").mem);
        assert_eq!(BxStr::empty(), bx(""));
    }

    #[test]
    fn trailing_white_space_is_cut_but_one_escape_kept() {
        let len = |s: &str| btrim_len(&s.chars().collect::<Vec<_>>());
        assert_eq!(len("ab \t\n"), 2);
        assert_eq!(len("ab\x1b[0m  "), 6);
        assert_eq!(len("ab\x1b[0m\x1b[1m "), 6);
        assert_eq!(len("  \n"), 0);
        assert_eq!(len("a\u{3000}\u{a0}"), 1);
    }

    #[test]
    fn tabs_expand_to_eight() {
        let exp = |s: &str| {
            expand_tabs(&s.chars().collect::<Vec<_>>())
                .into_iter()
                .collect::<String>()
        };
        assert_eq!(exp("a\tb"), "a       b");
        assert_eq!(exp("12345678\tx"), "12345678        x");
        let long = vec!['x'; 20_000];
        assert_eq!(expand_tabs(&long).len(), 16_370);
    }

    #[test]
    fn advance_steps() {
        let s: Vec<char> = "\x1b[1;2mZ\x1b".chars().collect();
        assert_eq!(advance_next(&s, 0), (6, 6));
        assert_eq!(advance_next(&s, 6), (7, 0));
        assert_eq!(advance_next(&s, 7), (8, 1));
        assert_eq!(advance_next(&s, 8), (8, 0));
    }

    #[test]
    fn blank_classes() {
        assert!(uc_is_blank('\u{2003}'));
        assert!(!uc_is_blank('\u{a0}'));
        assert!(!uc_is_blank('\u{2007}'));
        assert!(is_allowed_in_shape('\t'));
        assert!(!is_allowed_in_shape('\n'));
        assert!(!is_allowed_in_value(ESC));
        assert!(is_allowed_in_value('é'));
    }

    /// Strings at the refusal's and the escape sequences' edges.
    const EDGES: [&str; 12] = [
        "plain",
        "a\u{1}b",
        "\u{85}",
        "x\x1b[\u{1}31m y",
        "\x1b\u{1}",
        "ok\x1b(\u{85}B\u{2}",
        "\t\r\n\x1b",
        "  ab \x1b[0m  ",
        "\x1b[31mred  \x1b[0m\t ",
        "日本 \u{3000}",
        "   ",
        "a\u{2003}\x1b[1m\u{2003}",
    ];

    /// The unmeasured trim writes what `bxs_from_unicode`, `bxs_rtrim` and
    /// `bxs_to_output` write, measured.
    #[test]
    fn a_line_trimmed_unmeasured_is_written_as_measured() {
        for s in EDGES {
            for colour in [false, true] {
                let chars: Vec<char> = s.chars().collect();
                let measured = BxStr::new(chars.clone())
                    .unwrap_or_default()
                    .rtrim()
                    .to_output(colour);
                let mut unmeasured = String::new();
                BxStr::output_trimmed(chars, colour, &mut unmeasured);
                assert_eq!(unmeasured, measured, "{s:?}, colour {colour}");
            }
        }
    }

    #[test]
    fn refused_finds_the_character_new_refuses() {
        for s in EDGES {
            let chars: Vec<char> = s.chars().collect();
            assert_eq!(BxStr::refused(&chars), BxStr::new(chars).err(), "{s:?}");
        }
    }

    /// The ASCII path's premise, on the tables in use: no ASCII character
    /// is `Extended_Pictographic` or an `Emoji_Modifier_Base`, so none starts a
    /// ZWJ or modifier sequence, and only a keycap's base before U+FE0F or
    /// U+20E3 starts a keycap. Every ASCII character, before each kind of
    /// sequence character, takes the width and leaves the rest the
    /// sequence rules give it.
    #[test]
    fn ascii_characters_skip_the_emoji_tables_as_the_rules_allow() {
        let t = emoji();
        let after: [&[char]; 9] = [
            &[],
            &['x'],
            &[VS16],
            &[KEYCAP],
            &[VS16, KEYCAP],
            &[ZWJ],
            &[ZWJ, '\u{1f600}'],
            &['\u{1f3fb}'],
            &[VS16, '\u{1f3fb}'],
        ];
        for c in (0u8..0x80).map(char::from) {
            assert!(!has(&t.pictographic, c), "{c:?}");
            assert!(!has(&t.modifier_base, c), "{c:?}");
            for rest in after {
                let s: Vec<char> = std::iter::once(c).chain(rest.iter().copied()).collect();
                let (mut fast, mut rules) = (0, 0);
                let width = width_with_emoji(&s, &mut fast);
                assert_eq!(
                    (width, fast),
                    (sequence_width(&s, &mut rules), rules),
                    "{s:?}"
                );
            }
        }
    }

    #[test]
    fn box_drawing_and_block_elements_skip_the_emoji_tables_safely() {
        let t = emoji();
        let after: [&[char]; 5] = [&[], &[VS16], &[KEYCAP], &[ZWJ, '\u{1f600}'], &['\u{1f3fb}']];
        for c in '\u{2500}'..='\u{259f}' {
            assert!(!has(&t.emoji, c), "{c:?}");
            assert!(!has(&t.presentation, c), "{c:?}");
            assert!(!has(&t.pictographic, c), "{c:?}");
            assert!(!has(&t.modifier_base, c), "{c:?}");
            assert!(!has(&t.modifier, c), "{c:?}");
            for rest in after {
                let s: Vec<char> = std::iter::once(c).chain(rest.iter().copied()).collect();
                let (mut fast, mut rules) = (0, 0);
                let width = width_with_emoji(&s, &mut fast);
                assert_eq!(
                    (width, fast),
                    (sequence_width(&s, &mut rules), rules),
                    "{s:?}"
                );
            }
        }
    }
}
