//! The config file's tokens: boxes' flex scanner, rule for rule.
//!
//! Ported from boxes 2.3.2's `src/lexer.l` (Copyright (c) 1999-2026
//! Thomas Jensen and the boxes contributors, GPL-3.0-only). flex reads
//! bytes and picks the longest match, the earlier rule on a tie; every
//! state below lists its rules in `lexer.l`'s order and does the same.
//! A `$` needs a newline after it, as flex's does: a string or a comment
//! on a last line without one doesn't match.

use crate::Messages;
use crate::text::BxStr;

/// The scanner's start conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Initial,
    Box,
    Sample,
    Shapes,
    Elastic,
    DelimSpec,
    Parent,
}

/// The tokens `parser.y` declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Tok {
    Parent,
    Shapes,
    Elastic,
    Padding,
    Sample,
    EndSample,
    Box,
    End,
    Unrec,
    Replace,
    Reverse,
    To,
    With,
    ChgDel,
    Tags,
    /// `author`, `designer` or `indent`, as written.
    Keyword(String),
    /// A word with non-ASCII letters (its value isn't used).
    BxWord,
    AsciiId(String),
    /// A string; `None` where boxes refused a character in it.
    Str(Option<BxStr>),
    /// A `parent` line's file name, trimmed; `None` as for `Str`.
    Filename(Option<BxStr>),
    Shape(usize),
    Number(i32),
    /// `global` (true) or `once`.
    RxpFlag(bool),
    DelimSpec,
    Sym(u8),
    Eof,
}

/// flex's fatal error: no rule matched (a lone CR on a `parent` line).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Jammed;

/// `LEX_SDELIM`: the characters a string may be delimited with.
const SDELIM: &[u8] = b"\"~'`!@%&*=:;<>?/|.\\";
/// `LEX_SDELIM_RECOMMENDED`.
const SDELIM_RECOMMENDED: &str = "\"~'!|";
/// shape.c: `shape_name`, in `shape_t`'s order (`lexer.l`'s rules too).
pub(crate) const SHAPE_NAMES: [&str; 16] = [
    "NW", "NNW", "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W",
    "WNW",
];
/// The UTF-8 byte order mark (`PBOM`).
const BOM: &[u8] = b"\xef\xbb\xbf";

/// One rule's match: its place in `lexer.l` and its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Match {
    rule: Rule,
    len: usize,
}

/// `lexer.l`'s rules, in its order (a tie goes to the earlier).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    White,
    DelimSpec,
    String,
    Parent,
    Sample,
    Tags,
    Elastic,
    Shapes,
    Box,
    /// `Replace` to `End`, by index into `BOX_WORDS`.
    BoxWord(usize),
    /// A shape name, by its index.
    ShapeName(usize),
    CloseParen,
    CloseBrace,
    Keyword,
    Delim,
    AsciiId,
    Word,
    Number,
    Symbol,
    Comment,
    Any,
}

/// `<BOX>Replace` to `<BOX>End`, in `lexer.l`'s order.
const BOX_WORDS: [&str; 8] = [
    "replace", "reverse", "padding", "to", "with", "global", "once", "end",
];

/// C's `strdup`: the bytes up to a NUL.
fn c_str(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .position(|&b| b == 0)
        .map_or(bytes, |n| &bytes[..n])
}

/// `u32_strconv_from_arg(.., "UTF-8")`: the bytes up to a NUL, each
/// invalid sequence read as one `?` (iconv's question-mark mode).
pub(crate) fn decode(bytes: &[u8]) -> Vec<char> {
    let mut out = Vec::with_capacity(bytes.len());
    for chunk in c_str(bytes).utf8_chunks() {
        out.extend(chunk.valid().chars());
        if !chunk.invalid().is_empty() {
            out.push('?');
        }
    }
    out
}

/// What [`to_bxstr`] prints for `bytes`, without building the string:
/// the refusal of the first character `bxs_from_unicode` refuses.
fn check_bxstr(bytes: &[u8], msgs: &mut Messages) {
    if let Some(c) = BxStr::refused(&decode(bytes)) {
        msgs.illegal_character(c);
    }
}

/// A string from the config: decoded, then `bxs_from_unicode`, whose
/// refusal boxes prints at once.
fn to_bxstr(bytes: &[u8], msgs: &mut Messages) -> Option<BxStr> {
    BxStr::new(decode(bytes))
        .map_err(|c| msgs.illegal_character(c))
        .ok()
}

/// The length of a case-insensitive `word` at the start of `s`.
fn keyword(s: &[u8], word: &str) -> Option<usize> {
    let w = word.as_bytes();
    (s.len() >= w.len() && s[..w.len()].eq_ignore_ascii_case(w)).then_some(w.len())
}

/// The length of a UTF-8 sequence at the start of `s` (`UTF_8`: the
/// well-formed ones).
fn utf8_len(s: &[u8]) -> usize {
    let b = |i: usize| s.get(i).copied().unwrap_or(0);
    let cont = |i: usize| (0x80..=0xbf).contains(&b(i));
    match b(0) {
        0xc2..=0xdf if cont(1) => 2,
        0xe0 if (0xa0..=0xbf).contains(&b(1)) && cont(2) => 3,
        0xe1..=0xec | 0xee | 0xef if cont(1) && cont(2) => 3,
        0xed if (0x80..=0x9f).contains(&b(1)) && cont(2) => 3,
        0xf0 if (0x90..=0xbf).contains(&b(1)) && cont(2) && cont(3) => 4,
        0xf1..=0xf3 if cont(1) && cont(2) && cont(3) => 4,
        0xf4 if (0x80..=0x8f).contains(&b(1)) && cont(2) && cont(3) => 4,
        _ => 0,
    }
}

/// `PASCII_ID`: `[a-zA-Z][a-zA-Z0-9_-]*`.
fn ascii_id_len(s: &[u8]) -> usize {
    if !s.first().is_some_and(u8::is_ascii_alphabetic) {
        return 0;
    }
    1 + s[1..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
        .count()
}

/// `PWORD`: a letter or a UTF-8 sequence, then letters, digits, `_`,
/// `-` or UTF-8 sequences.
fn word_len(s: &[u8]) -> usize {
    let mut i = if s.first().is_some_and(u8::is_ascii_alphabetic) {
        1
    } else {
        utf8_len(s)
    };
    if i == 0 {
        return 0;
    }
    while i < s.len() {
        let b = s[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            i += 1;
        } else {
            let n = utf8_len(&s[i..]);
            if n == 0 {
                break;
            }
            i += n;
        }
    }
    i
}

/// `.*$`: the rest of the line, when a newline ends it.
fn to_eol(s: &[u8]) -> Option<usize> {
    s.iter().position(|&b| b == b'\n')
}

/// `[ \t\r]*$` after `ends` at `s`: the length with the blanks, when a
/// newline follows.
fn ends_eol(s: &[u8]) -> Option<usize> {
    let n = keyword(s, "ends")?;
    let blanks = s[n..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r'))
        .count();
    (s.get(n + blanks) == Some(&b'\n')).then_some(n + blanks)
}

/// The scanner, with its `pass_to_flex` data.
#[derive(Debug)]
pub(crate) struct Lexer<'a> {
    buf: &'a [u8],
    pos: usize,
    /// `yylineno`.
    pub(crate) line: usize,
    state: State,
    /// flex's at-beginning-of-line flag: the last match ended a line.
    at_bol: bool,
    /// The string delimiter and escape character.
    sdel: u8,
    sesc: u8,
    /// `yyerrcnt`: the counted messages of this design.
    errcnt: u32,
    /// The next newline from a place before `pos` on its line: a line's
    /// end is found once, however many strings the line holds.
    eol: Option<(usize, Option<usize>)>,
    /// The parser drops the next token unless it is a `BOX`, a `parent`
    /// or the end: a string's text isn't built then, only checked for the
    /// message a refused character prints.
    pub(crate) dropping: bool,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            line: 1,
            state: State::Initial,
            at_bol: true,
            sdel: b'"',
            sesc: b'\\',
            errcnt: 0,
            eol: None,
            dropping: false,
        }
    }

    /// The length of the rest of the line when a newline ends it (`.*$`).
    fn line_rest(&mut self) -> Option<usize> {
        let pos = self.pos;
        let nl = match self.eol {
            Some((from, nl)) if from <= pos && nl.is_none_or(|n| pos <= n) => nl,
            _ => {
                let nl = to_eol(&self.buf[pos..]).map(|n| pos + n);
                self.eol = Some((pos, nl));
                nl
            }
        };
        nl.map(|n| n - pos)
    }

    /// Consumes `n` bytes, counting their newlines.
    fn consume(&mut self, n: usize) -> &'a [u8] {
        let text = &self.buf[self.pos..self.pos + n];
        self.line += text.split(|&b| b == b'\n').count() - 1;
        self.at_bol = text.last() == Some(&b'\n');
        self.pos += n;
        text
    }

    /// One of the lexer's counted messages (at most five per design).
    fn counted(&mut self, msgs: &mut Messages, text: &[u8]) {
        if self.errcnt < 5 {
            msgs.at(self.line, text);
        }
        self.errcnt += 1;
    }

    /// The next token.
    ///
    /// # Errors
    /// [`Jammed`] where flex's scanner would stop the program.
    pub(crate) fn next(&mut self, msgs: &mut Messages) -> Result<Tok, Jammed> {
        loop {
            if self.pos >= self.buf.len() {
                return Ok(Tok::Eof);
            }
            let tok = match self.state {
                State::Sample => self.sample(msgs),
                State::Parent => self.parent(msgs)?,
                _ => {
                    let eol = self.line_rest();
                    let m = self.best(eol);
                    self.act(m, msgs)
                }
            };
            if let Some(tok) = tok {
                return Ok(tok);
            }
        }
    }

    /// The longest match among the current state's rules; `eol` is the
    /// rest of the line's length when a newline ends it.
    fn best(&self, eol: Option<usize>) -> Match {
        let s = &self.buf[self.pos..];
        let st = self.state;
        // flex: the longest match, then the earliest rule.
        let mut best = Match {
            rule: Rule::Any,
            len: 0,
        };
        let mut add = |rule: Rule, len: Option<usize>| {
            if let Some(len) = len.filter(|&n| n > 0)
                && (len > best.len || (len == best.len && rule < best.rule))
            {
                best = Match { rule, len };
            }
        };
        let general = st != State::Sample && st != State::Parent;
        // White space: no other rule starts with it, or `.` ties.
        // Batch consecutive whitespace in one step (`act` simply drops it
        // and `consume` tracks newlines and `at_bol`).
        if general && matches!(s[0], b' ' | b'\t' | b'\r' | b'\n') {
            let len = s
                .iter()
                .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                .count();
            return Match {
                rule: Rule::White,
                len,
            };
        }
        if general {
            add(Rule::White, s.starts_with(BOM).then_some(3));
        }
        if st == State::DelimSpec {
            let run = s
                .iter()
                .take_while(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                .count();
            add(Rule::DelimSpec, Some(run));
        }
        // A string starts at the current delimiter only (the REJECT).
        if matches!(st, State::Box | State::Shapes) && s[0] == self.sdel && SDELIM.contains(&s[0]) {
            add(Rule::String, eol);
        }
        // Every keyword and shape name starts with a letter.
        let letter = s[0].is_ascii_alphabetic();
        if st == State::Initial && letter {
            add(Rule::Parent, keyword(s, "parent"));
            add(Rule::Box, keyword(s, "box"));
        }
        if st == State::Box && letter {
            add(Rule::Sample, keyword(s, "sample"));
            add(Rule::Tags, keyword(s, "tags"));
            add(Rule::Elastic, keyword(s, "elastic"));
            add(Rule::Shapes, keyword(s, "shapes"));
            for (i, w) in BOX_WORDS.iter().enumerate() {
                add(Rule::BoxWord(i), keyword(s, w));
            }
            for w in ["author", "designer", "indent"] {
                add(Rule::Keyword, keyword(s, w));
            }
            add(
                Rule::Delim,
                keyword(s, "delimiter").or_else(|| keyword(s, "delim")),
            );
        }
        if st == State::Box {
            let sign = usize::from(matches!(s[0], b'+' | b'-'));
            let digits = s[sign..].iter().take_while(|b| b.is_ascii_digit()).count();
            add(Rule::Number, (digits > 0).then_some(sign + digits));
        }
        if matches!(st, State::Shapes | State::Elastic) && letter {
            for (i, name) in SHAPE_NAMES.iter().enumerate() {
                add(Rule::ShapeName(i), keyword(s, name));
            }
        }
        if st == State::Elastic {
            add(Rule::CloseParen, (s[0] == b')').then_some(1));
        }
        if st == State::Shapes {
            add(Rule::CloseBrace, (s[0] == b'}').then_some(1));
        }
        if matches!(st, State::Initial | State::Box) {
            add(Rule::AsciiId, Some(ascii_id_len(s)));
            add(Rule::Word, Some(word_len(s)));
        }
        if matches!(st, State::Box | State::Shapes | State::Elastic) {
            add(Rule::Symbol, b",(){}".contains(&s[0]).then_some(1));
        }
        if general && st != State::DelimSpec {
            add(Rule::Comment, if s[0] == b'#' { eol } else { None });
            add(Rule::Any, (s[0] != b'\n').then_some(1));
        }
        // Every state with these rules has `.`, which matches a byte.
        Match {
            len: best.len.max(1),
            ..best
        }
    }

    /// A rule's action; `None` where it returns no token.
    fn act(&mut self, m: Match, msgs: &mut Messages) -> Option<Tok> {
        if m.rule == Rule::String {
            return Some(self.string(m.len, msgs));
        }
        let text = self.consume(m.len);
        let tok = match m.rule {
            Rule::White | Rule::Comment => return None,
            Rule::DelimSpec => {
                self.state = State::Box;
                if self.change_delimiters(c_str(text), msgs) {
                    Tok::DelimSpec
                } else {
                    Tok::Unrec
                }
            }
            Rule::Parent => {
                self.state = State::Parent;
                Tok::Parent
            }
            Rule::Sample => {
                self.state = State::Sample;
                Tok::Sample
            }
            Rule::Tags => Tok::Tags,
            Rule::Elastic => {
                self.state = State::Elastic;
                Tok::Elastic
            }
            Rule::Shapes => {
                self.state = State::Shapes;
                Tok::Shapes
            }
            Rule::Box => {
                self.state = State::Box;
                self.errcnt = 0;
                (self.sesc, self.sdel) = (b'\\', b'"');
                Tok::Box
            }
            Rule::BoxWord(i) => self.box_word(i),
            Rule::ShapeName(i) => Tok::Shape(i),
            Rule::CloseParen | Rule::CloseBrace => {
                self.state = State::Box;
                Tok::Sym(text[0])
            }
            Rule::Keyword => Tok::Keyword(String::from_utf8_lossy(text).into_owned()),
            Rule::Delim => {
                self.state = State::DelimSpec;
                Tok::ChgDel
            }
            Rule::AsciiId => Tok::AsciiId(String::from_utf8_lossy(text).into_owned()),
            Rule::Word => {
                // Checked for the message a refused character prints.
                check_bxstr(text, msgs);
                Tok::BxWord
            }
            Rule::Number => Tok::Number(atoi(text)),
            Rule::Symbol => Tok::Sym(text[0]),
            // A string was read before anything was consumed.
            Rule::Any | Rule::String => Tok::Unrec,
        };
        Some(tok)
    }

    /// `<BOX>Replace` to `<BOX>End`.
    fn box_word(&mut self, i: usize) -> Tok {
        match i {
            0 => Tok::Replace,
            1 => Tok::Reverse,
            2 => Tok::Padding,
            3 => Tok::To,
            4 => Tok::With,
            5 => Tok::RxpFlag(true),
            6 => Tok::RxpFlag(false),
            _ => {
                self.state = State::Initial;
                (self.sesc, self.sdel) = (b'\\', b'"');
                Tok::End
            }
        }
    }

    /// `<BOX,SHAPES>{SDELIM}.*$`: the string up to the next delimiter on
    /// its line (`line` bytes from the opening one), the escape character
    /// taking the one after it literally; the rest of the line goes back to
    /// the scanner. A NUL ends the text flex copies with `strdup`, so a
    /// string with one before its closing delimiter is unterminated.
    fn string(&mut self, line: usize, msgs: &mut Messages) -> Tok {
        let text = &self.buf[self.pos..self.pos + line];
        let mut out = Vec::new();
        let mut i = 1;
        while i < text.len() && text[i] != 0 {
            let b = text[i];
            if b == self.sesc {
                i += 1;
                match text.get(i).filter(|&&e| e != 0) {
                    Some(&escaped) => out.push(escaped),
                    None => break,
                }
            } else if b == self.sdel {
                // yyless: everything after the closing delimiter.
                self.consume(i + 1);
                if self.dropping {
                    check_bxstr(&out, msgs);
                    return Tok::Str(None);
                }
                return Tok::Str(to_bxstr(&out, msgs));
            } else {
                out.push(b);
            }
            i += 1;
        }
        self.consume(line);
        if self.errcnt < 5 {
            let mut message = b"Unterminated String -- ".to_vec();
            message.extend_from_slice(c_str(text));
            msgs.at(self.line, &message);
        }
        self.errcnt += 1;
        Tok::Unrec
    }

    /// `change_string_delimiters`.
    fn change_delimiters(&mut self, spec: &[u8], msgs: &mut Messages) -> bool {
        if spec.len() != 2 {
            let mut message = b"invalid string delimiter specification -- ".to_vec();
            message.extend_from_slice(spec);
            msgs.at(self.line, &message);
            return false;
        }
        if spec[0] == spec[1] {
            msgs.at(
                self.line,
                b"string delimiter and escape char may not be the same",
            );
            return false;
        }
        if !SDELIM.contains(&spec[1]) {
            let mut message = b"invalid string delimiter -- ".to_vec();
            message.push(spec[1]);
            message.extend_from_slice(format!(" (try one of {SDELIM_RECOMMENDED})").as_bytes());
            msgs.at(self.line, &message);
            return false;
        }
        (self.sesc, self.sdel) = (spec[0], spec[1]);
        true
    }

    /// The `PARENT` state: the rest of the line is the file name.
    fn parent(&mut self, msgs: &mut Messages) -> Result<Option<Tok>, Jammed> {
        let s = &self.buf[self.pos..];
        let name = s.iter().take_while(|b| !matches!(b, b'\r' | b'\n')).count();
        let eol = match s {
            [b'\n', ..] => 1,
            [b'\r', b'\n', ..] => 2,
            _ => 0,
        };
        if name == 0 && eol == 0 {
            return Err(Jammed);
        }
        self.state = State::Initial;
        if name >= eol {
            let text = self.consume(name);
            let trimmed = to_bxstr(text, msgs).map(|s| s.trim());
            Ok(Some(Tok::Filename(trimmed)))
        } else {
            self.consume(eol);
            Ok(None)
        }
    }

    /// The `SAMPLE` state: lines gathered (`yymore`) up to an `ends`
    /// line, which `<SAMPLE>ends[ \t\r]*$` then reads again.
    fn sample(&mut self, msgs: &mut Messages) -> Option<Tok> {
        let start = self.pos;
        loop {
            let s = &self.buf[self.pos..];
            if s.is_empty() {
                // End of file: flex drops the gathered text.
                return None;
            }
            let anchored = if self.at_bol {
                let indent = s.iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
                ends_eol(&s[indent..]).map(|n| indent + n)
            } else {
                None
            };
            let plain = ends_eol(s);
            if let Some(len) = anchored.filter(|&n| plain.is_none_or(|p| n >= p)) {
                return Some(self.sample_block(start, len, msgs));
            }
            if plain.is_some() {
                self.consume(plain.unwrap_or_default());
                self.state = State::Box;
                return Some(Tok::EndSample);
            }
            if s[0] == b'\n' && self.pos == start {
                // A newline with nothing gathered before it is dropped.
                self.consume(1);
                return None;
            }
            // Jump directly to the next byte that can start an `ends`
            // terminator (`e`/`E`) or a new line (`\n`, setting `at_bol`).
            let step = if s[0] == b'\n' {
                1
            } else {
                s[1..]
                    .iter()
                    .position(|&b| matches!(b, b'e' | b'E' | b'\n'))
                    .map_or(s.len(), |i| i + 1)
            };
            self.consume(step);
        }
    }

    /// `<SAMPLE>^[ \t]*ends[ \t\r]*$`: the gathered sample, `ends` given
    /// back to the scanner.
    fn sample_block(&mut self, start: usize, len: usize, msgs: &mut Messages) -> Tok {
        let indent = self.buf[self.pos..]
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        self.consume(len);
        // yyless: back to the `e` of `ends`.
        self.pos -= len - indent;
        self.at_bol = false;
        let text = c_str(&self.buf[start..self.pos]);
        // btrim: no trailing newlines, CRs, tabs or spaces.
        let kept = text.len()
            - text
                .iter()
                .rev()
                .take_while(|b| matches!(b, b'\n' | b'\r' | b'\t' | b' '))
                .count();
        if kept == 0 {
            self.counted(msgs, b"SAMPLE block must not be empty");
            return Tok::Unrec;
        }
        if self.dropping {
            check_bxstr(&text[..kept], msgs);
            return Tok::Str(None);
        }
        let mut sample = to_bxstr(&text[..kept], msgs).map_or_else(Vec::new, |s| s.rtrim().mem);
        sample.push('\n');
        Tok::Str(BxStr::new(sample).ok())
    }
}

/// C's `atoi` on glibc: `strtol`, saturated to `long`, then cut to `int`.
fn atoi(text: &[u8]) -> i32 {
    let negative = text[0] == b'-';
    let mut value: i64 = 0;
    for &b in text.iter().skip_while(|b| matches!(b, b'+' | b'-')) {
        value = value.saturating_mul(10).saturating_add(i64::from(b - b'0'));
    }
    if negative {
        value = if value == i64::MAX { i64::MIN } else { -value };
    }
    let low = u32::try_from(value.rem_euclid(1 << 32)).unwrap_or_default();
    i32::from_ne_bytes(low.to_ne_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(src: &str) -> (Vec<Tok>, Vec<String>) {
        let mut msgs = Messages::new("f.cfg".into(), false);
        let mut lx = Lexer::new(src.as_bytes());
        let mut out = Vec::new();
        loop {
            match lx.next(&mut msgs) {
                Ok(Tok::Eof) | Err(_) => break,
                Ok(t) => out.push(t),
            }
        }
        (out, msgs.lines())
    }

    fn s(text: &str) -> Tok {
        Tok::Str(BxStr::new(text.chars().collect()).ok())
    }

    #[test]
    fn keywords_win_ties_and_lose_to_longer_words() {
        let (t, _) = tokens("BOX boxes\nend endx\n");
        assert_eq!(
            t,
            vec![
                Tok::Box,
                Tok::AsciiId("boxes".into()),
                Tok::End,
                Tok::AsciiId("endx".into())
            ]
        );
        let (t, _) = tokens("box a\ndelim ?\" Delimiter x\" Delimit ");
        assert_eq!(t[2], Tok::ChgDel);
        assert_eq!(t[3], Tok::DelimSpec);
        assert_eq!(t[4], Tok::ChgDel);
        assert_eq!(t[5], Tok::DelimSpec, "x\" is one");
        assert_eq!(t[6], Tok::AsciiId("Delimit".into()));
    }

    #[test]
    fn strings_and_escapes() {
        let (t, m) = tokens("box a\nx \"a\\\"b\" \"c\\\\\" \"d\n");
        assert_eq!(t[3], s("a\"b"));
        assert_eq!(t[4], s("c\\"));
        assert_eq!(t[5], Tok::Unrec);
        assert_eq!(m, vec!["boxes: f.cfg: line 2: Unterminated String -- \"d"]);
        let (t, _) = tokens("box a\nx \"no newline\"");
        assert_eq!(t[3], Tok::Unrec, "a string needs a newline after its line");
        let (t, _) = tokens("box a\ndelim ?' 'x?'y'\n");
        assert_eq!(t[4], s("x'y"));
    }

    #[test]
    fn a_nul_ends_a_string() {
        let (t, m) = tokens("box a\nx \"a\0b\"\n");
        assert_eq!(t[3], Tok::Unrec);
        assert_eq!(m, vec!["boxes: f.cfg: line 2: Unterminated String -- \"a"]);
    }

    #[test]
    fn delimiter_errors() {
        let (_, m) = tokens("box a\ndelim abc\ndelim aa\ndelim ab\n");
        assert_eq!(
            m,
            vec![
                "boxes: f.cfg: line 2: invalid string delimiter specification -- abc",
                "boxes: f.cfg: line 3: string delimiter and escape char may not be the same",
                "boxes: f.cfg: line 4: invalid string delimiter -- b (try one of \"~'!|)",
            ]
        );
    }

    #[test]
    fn samples() {
        let (t, _) = tokens("box a\nsample\n\n  x\n\n  y  \n  ends\nshapes");
        assert_eq!(t[2], Tok::Sample);
        assert_eq!(t[3], s("  x\n\n  y\n"));
        assert_eq!(t[4], Tok::EndSample);
        assert_eq!(t[5], Tok::Shapes);
        let (t, m) = tokens("box a\nsample\nends\n");
        assert_eq!(t[3..], [Tok::Unrec, Tok::EndSample]);
        assert_eq!(
            m,
            vec!["boxes: f.cfg: line 3: SAMPLE block must not be empty"]
        );
        let (t, _) = tokens("box a\nsample x ends\n");
        assert_eq!(t[3], Tok::EndSample, "a mid-line ends ends the sample");
        let (t, _) = tokens("box a\nsample x ENDS\n");
        assert_eq!(t[3], Tok::EndSample, "a mid-line ENDS ends the sample");
        let (t, _) = tokens("box a\nsample\n x\nENDS \r\n");
        assert_eq!(t[3], s(" x\n"));
        let (t, _) = tokens("box a\nsample\n x\nends");
        assert_eq!(t.len(), 3, "no newline after ends: the file ends first");
    }

    /// A string or sample read for a token the parser drops isn't built,
    /// and a character `bxs_from_unicode` refuses in it is reported as
    /// when it is built.
    #[test]
    fn a_dropped_string_reports_what_a_built_one_does() {
        let read = |dropping: bool| {
            let src = "box a\nx \"a\u{85}\" \"ok\"\nsample\n b\u{85}\nends\nsample\n c\nends\n";
            let mut msgs = Messages::new("f.cfg".into(), false);
            let mut lx = Lexer::new(src.as_bytes());
            lx.dropping = dropping;
            let mut built = Vec::new();
            loop {
                match lx.next(&mut msgs) {
                    Ok(Tok::Eof) | Err(_) => break,
                    Ok(Tok::Str(s)) => built.push(s.is_some()),
                    Ok(_) => {}
                }
            }
            (built, msgs.lines())
        };
        let (built, messages) = read(false);
        // A sample with a refused character is built empty.
        assert_eq!(built, [false, true, true, true]);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(read(true), (vec![false; 4], messages));
    }

    #[test]
    fn counted_messages_stop_at_five_per_design() {
        let src = "box a\n\"\n\"\n\"\n\"\n\"\n\"\nend a\nbox b\n\"\n";
        let (_, m) = tokens(src);
        assert_eq!(m.len(), 6);
        assert!(m[5].contains("line 10"));
    }

    #[test]
    fn parent_lines() {
        let (t, _) = tokens("parent\r\nparent  /x/y  \nparent\nparent \r\n");
        assert_eq!(t[0], Tok::Parent, "a CRLF right after parent ends it");
        let t = t[1..].to_vec();
        assert_eq!(t[0], Tok::Parent);
        assert_eq!(
            t[1],
            Tok::Filename(BxStr::new("/x/y".chars().collect()).ok())
        );
        assert_eq!(t[2], Tok::Parent);
        assert_eq!(t[3], Tok::Parent);
        assert_eq!(t[4], Tok::Filename(Some(BxStr::empty())));
        let mut msgs = Messages::new("f".into(), false);
        let mut lx = Lexer::new(b"parent\rx\n");
        assert_eq!(lx.next(&mut msgs), Ok(Tok::Parent));
        assert_eq!(lx.next(&mut msgs), Err(Jammed));
    }

    #[test]
    fn shapes_elastic_and_symbols() {
        let (t, _) = tokens("box a\nshapes { NNW (\"x\") }\nelastic (n, wsw)\npadding { a -2 }\n");
        assert_eq!(
            t[2..],
            [
                Tok::Shapes,
                Tok::Sym(b'{'),
                Tok::Shape(1),
                Tok::Sym(b'('),
                s("x"),
                Tok::Sym(b')'),
                Tok::Sym(b'}'),
                Tok::Elastic,
                Tok::Sym(b'('),
                Tok::Shape(2),
                Tok::Sym(b','),
                Tok::Shape(13),
                Tok::Sym(b')'),
                Tok::Padding,
                Tok::Sym(b'{'),
                Tok::AsciiId("a".into()),
                Tok::Number(-2),
                Tok::Sym(b'}'),
            ]
        );
    }

    #[test]
    fn words_comments_and_marks() {
        let (t, _) = tokens(
            "\u{feff} box gr\u{fc}n # c\nglobal once replace reverse to with tags author\n#x",
        );
        assert_eq!(t[0], Tok::Box);
        assert_eq!(t[1], Tok::BxWord);
        assert_eq!(
            t[2..10],
            [
                Tok::RxpFlag(true),
                Tok::RxpFlag(false),
                Tok::Replace,
                Tok::Reverse,
                Tok::To,
                Tok::With,
                Tok::Tags,
                Tok::Keyword("author".into())
            ]
        );
        assert_eq!(t[10], Tok::Unrec, "a comment needs a newline");
        let (t, _) = tokens("\u{feff}box");
        assert_eq!(
            t,
            vec![Tok::BxWord],
            "a mark joined to a word is part of it"
        );
        let (t, _) = tokens("\u{feff} box");
        assert_eq!(t, vec![Tok::Box]);
    }

    #[test]
    fn numbers_as_atoi_reads_them() {
        assert_eq!(atoi(b"42"), 42);
        assert_eq!(atoi(b"-7"), -7);
        assert_eq!(atoi(b"+3"), 3);
        assert_eq!(atoi(b"99999999999"), 1_215_752_191);
        assert_eq!(atoi(b"99999999999999999999"), -1);
        assert_eq!(atoi(b"-99999999999999999999"), 0);
    }

    #[test]
    fn utf8_sequences() {
        assert_eq!(utf8_len("é".as_bytes()), 2);
        assert_eq!(utf8_len("日".as_bytes()), 3);
        assert_eq!(utf8_len("😀".as_bytes()), 4);
        assert_eq!(utf8_len(b"\xed\xa0\x80"), 0);
        assert_eq!(utf8_len(b"\xe0\x80\x80"), 0);
        assert_eq!(utf8_len(b"\xf4\x90\x80\x80"), 0);
        assert_eq!(utf8_len(b"\xc3"), 0);
        assert_eq!(decode(b"a\xffb\xe2\x82x\0z"), vec!['a', '?', 'b', '?', 'x']);
    }

    /// The Unicode Standard's well-formed sequences (Table 3-7) at each
    /// lead byte's edges, and each continuation byte missing in turn.
    #[test]
    fn utf8_sequences_at_their_edges() {
        let well_formed: [&[u8]; 14] = [
            b"\xc2\x80",
            b"\xdf\xbf",
            b"\xe0\xa0\x80",
            b"\xe0\xbf\xbf",
            b"\xe1\x80\x80",
            b"\xec\xbf\xbf",
            b"\xed\x80\x80",
            b"\xed\x9f\xbf",
            b"\xee\x80\x80",
            b"\xef\xbf\xbf",
            b"\xf0\x90\x80\x80",
            b"\xf1\x80\x80\x80",
            b"\xf3\xbf\xbf\xbf",
            b"\xf4\x8f\xbf\xbf",
        ];
        for s in well_formed {
            assert_eq!(utf8_len(s), s.len(), "{s:x?}");
        }
        let ill_formed: [&[u8]; 16] = [
            b"\xc1\xbf",
            b"\xc2A",
            b"\xe0\x9f\x80",
            b"\xe0\xa0A",
            b"\xe1A\x80",
            b"\xe1\x80A",
            b"\xed\xa0\x80",
            b"\xed\x80A",
            b"\xf0\x8f\x80\x80",
            b"\xf0\x90A\x80",
            b"\xf0\x90\x80A",
            b"\xf1A\x80\x80",
            b"\xf1\x80A\x80",
            b"\xf1\x80\x80A",
            b"\xf4\x80\x80A",
            b"\xf5\x80\x80\x80",
        ];
        for s in ill_formed {
            assert_eq!(utf8_len(s), 0, "{s:x?}");
        }
    }

    #[test]
    fn a_refused_character_is_reported_where_it_is_read() {
        let (t, m) = tokens("box a\nx \"a\u{85}\"\n");
        assert_eq!(t[3], Tok::Str(None));
        assert_eq!(
            m,
            vec!["boxes: illegal character '\u{85}' (0x00000085) encountered in string"]
        );
    }
}
