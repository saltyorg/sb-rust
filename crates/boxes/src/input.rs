//! The text to frame: its lines, tabs, indent and replace rules.
//!
//! Ported from boxes 2.3.2's `src/input.c` (Copyright (c) 1999-2026
//! Thomas Jensen and the boxes contributors, GPL-3.0-only), for `-t 8e`
//! and a UTF-8 text.

use crate::generate::MAX_OUTPUT;
use crate::lexer::decode;
use crate::parser::Design;
use crate::rules;
use crate::text::{BxStr, btrim_len, expand_tabs};

/// boxes.h: `LINE_MAX_BYTES`: `fgets` reads at most one more byte than
/// this per line, so a longer line is read as several.
const LINE_MAX_BYTES: usize = 16_382;
/// sb's limit on the text's lines (boxes spec, "Limits"): each is a line
/// of the box, so more than this many can't fit in the box's limit with
/// any design's sides, and it bounds what the lines take in memory.
pub(crate) const MAX_LINES: usize = 65_536;

/// boxes.h: `input_t`, what drawing reads.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Input {
    pub(crate) lines: Vec<BxStr>,
    /// The text's last line ended with a line break.
    pub(crate) final_newline: bool,
    /// Columns of indent common to the lines.
    pub(crate) indent: usize,
    /// The widest line's columns.
    pub(crate) maxline: usize,
}

/// Why the text couldn't be drawn.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// A character boxes refuses (it then crashes).
    Illegal(char),
    /// A replace rule that doesn't compile or run: its line, the reason.
    Rule(usize, String),
    /// The lines would make the box larger than sb's limit.
    TooLarge,
    /// The rules passed sb's work budget: the rule it stopped in.
    Work(usize),
}

/// `read_all_input`: `fgets` lines, each decoded as UTF-8 up to a NUL,
/// trailing white space cut, tabs expanded.
///
/// # Errors
/// The first character boxes refuses, or more than [`MAX_LINES`] lines.
fn read_lines(text: &[u8]) -> Result<(Vec<BxStr>, bool), Fault> {
    // One line a newline, and one more after the last: no growing.
    let newlines = text.split(|&b| b == b'\n').count();
    let mut lines = Vec::with_capacity(newlines.min(MAX_LINES));
    let mut final_newline = false;
    let mut rest = text;
    while !rest.is_empty() {
        if lines.len() == MAX_LINES {
            return Err(Fault::TooLarge);
        }
        let max = rest.len().min(LINE_MAX_BYTES + 1);
        let len = rest[..max]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(max, |n| n + 1);
        if rest[0] == b'\n' {
            rest = &rest[1..];
            final_newline = true;
            lines.push(BxStr::empty());
            continue;
        }
        let chars = decode(&rest[..len]);
        rest = &rest[len..];
        final_newline = matches!(chars.last(), Some('\n' | '\r'));
        let kept = btrim_len(&chars);
        lines.push(if kept > 0 {
            BxStr::new(expand_tabs(&chars[..kept])).map_err(Fault::Illegal)?
        } else {
            BxStr::empty()
        });
    }
    Ok((lines, final_newline))
}

/// input.c: `get_indent`: the least indent of the lines that aren't
/// empty (boxes starts from `LINE_MAX_BYTES`).
fn get_indent(lines: &[BxStr]) -> usize {
    lines
        .iter()
        .filter(|l| l.num_columns > 0)
        .map(|l| l.indent.min(LINE_MAX_BYTES))
        .min()
        .unwrap_or(0)
}

/// `read_all_input` and `analyze_input`: the lines, their indent taken
/// out unless the design keeps it (`indent "text"`), then the replace
/// rules.
///
/// # Errors
/// [`Fault`].
pub(crate) fn analyze(text: &[u8], design: &Design) -> Result<Input, Fault> {
    let (lines, final_newline) = read_lines(text)?;
    let mut input = Input {
        maxline: lines.iter().map(|l| l.num_columns).max().unwrap_or(0),
        lines,
        final_newline,
        indent: 0,
    };
    if input.lines.is_empty() {
        return Ok(input);
    }
    input.indent = get_indent(&input.lines);
    if design.indentmode != 't' && input.indent > 0 {
        for line in &mut input.lines {
            if line.num_columns >= input.indent {
                *line = line.cut_front(input.indent);
            }
        }
        input.maxline = input.maxline.saturating_sub(input.indent);
    }
    apply_substitutions(&mut input, design)?;
    Ok(input)
}

/// input.c: `apply_substitutions`: every rule compiled first, then each
/// line through each rule in order, within sb's work budget.
fn apply_substitutions(input: &mut Input, design: &Design) -> Result<(), Fault> {
    let budget = rules::Budget::new(rules::MAX_WORK);
    let compiled = design
        .reprules
        .iter()
        .map(|r| {
            rules::compile(&r.search.mem, &r.replace.mem, r.global)
                .map_err(|why| Fault::Rule(r.line, why))
        })
        .collect::<Result<Vec<_>, _>>()?;
    // What the lines show is in the box: past sb's limit on it, boxes'
    // work stops (a rule can make a line much longer).
    let mut shown = 0;
    for line in &mut input.lines {
        for (rule, spec) in compiled.iter().zip(&design.reprules) {
            let subject: String = line.mem.iter().collect();
            let replaced = rule.replace(&subject, &budget).map_err(|fail| match fail {
                rules::Fail::Reason(why) => Fault::Rule(spec.line, why),
                rules::Fail::TooLarge => Fault::TooLarge,
                rules::Fail::Work => Fault::Work(spec.line),
            })?;
            // boxes reads the result as a C string: up to a NUL.
            let kept = replaced.chars().take_while(|&c| c != '\0').collect();
            *line = BxStr::new(kept).map_err(Fault::Illegal)?;
            input.maxline = input.maxline.max(line.num_columns);
        }
        shown += line.shown_len();
        if shown > MAX_OUTPUT {
            return Err(Fault::TooLarge);
        }
    }
    if design.indentmode == 't' {
        input.indent = get_indent(&input.lines);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design(indentmode: char) -> Design {
        Design {
            indentmode,
            ..Design::default()
        }
    }

    fn texts(input: &Input) -> Vec<String> {
        input.lines.iter().map(|l| l.mem.iter().collect()).collect()
    }

    #[test]
    fn lines_lose_their_common_indent_and_trailing_blanks() {
        let input = analyze(b"   ab  \n\n     c\t\n", &design('b')).unwrap();
        assert_eq!(texts(&input), vec!["ab", "", "  c"]);
        assert_eq!(
            (input.indent, input.maxline, input.final_newline),
            (3, 3, true)
        );
    }

    #[test]
    fn text_indent_mode_keeps_it() {
        let input = analyze(b"  a\n    b", &design('t')).unwrap();
        assert_eq!(texts(&input), vec!["  a", "    b"]);
        assert_eq!(
            (input.indent, input.maxline, input.final_newline),
            (2, 5, false)
        );
    }

    #[test]
    fn empty_and_blank_texts() {
        assert_eq!(analyze(b"", &design('b')).unwrap(), Input::default());
        let blank = analyze(b"\n\n", &design('b')).unwrap();
        assert_eq!((blank.lines.len(), blank.indent, blank.maxline), (2, 0, 0));
    }

    #[test]
    fn tabs_expand_and_long_lines_split_like_fgets() {
        let input = analyze(b"\tx\n", &design('n')).unwrap();
        assert_eq!(texts(&input), vec!["x"], "the tab's 8 columns are indent");
        let long = vec![b'x'; 16_384];
        let input = analyze(&long, &design('b')).unwrap();
        assert_eq!(input.lines.len(), 2);
        assert_eq!(
            input.lines[0].num_columns, 16_370,
            "cut as expand_tabs_into cuts"
        );
        assert_eq!(input.lines[1].num_columns, 1);
    }

    #[test]
    fn a_nul_ends_its_line_and_crs_count_as_breaks() {
        let input = analyze(b"a\0b\n", &design('b')).unwrap();
        assert_eq!(texts(&input), vec!["a"]);
        assert!(!input.final_newline);
        let input = analyze(b"a\r", &design('b')).unwrap();
        assert!(input.final_newline);
    }

    #[test]
    fn invalid_utf8_reads_as_question_marks_and_controls_are_refused() {
        let input = analyze(b"a\xffb\xe2\x82x\n", &design('b')).unwrap();
        assert_eq!(texts(&input), vec!["a?b?x"]);
        assert_eq!(
            analyze(b"a\x01b", &design('b')),
            Err(Fault::Illegal('\u{1}'))
        );
    }

    #[test]
    fn many_lines_share_the_least_indent() {
        let input = analyze("\u{3000}x\n  y\n".as_bytes(), &design('b')).unwrap();
        assert_eq!(input.indent, 2);
        assert_eq!(get_indent(&[]), 0);
    }
}
