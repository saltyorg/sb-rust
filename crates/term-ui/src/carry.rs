//! The colour codes a line leaves on (term-ui spec, the output lines'
//! colours): each drawn line is closed at its end, and what it left on
//! opens the next line of the same text, or of the same child's pipe
//! ([`Carry`]), so a coloured block shows on every line, as a terminal
//! shows it, while no colour runs past a row.
//!
//! Why not anstyle-parse's parser again: the lines read here come from
//! [`DisplayText`] with colour, which keeps only SGRs (`ESC [ [0-9;:]* m`)
//! as escapes, so each ESC starts one and its `m` ends it. No library
//! tracks which of a line's codes are still on.

use crate::DisplayText;

/// The SGR codes a run of lines has left on since its last full reset,
/// as written: each attribute's latest code, and a code that sets several
/// attributes at once (or one this doesn't know) once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Open(Vec<String>);

impl Open {
    /// Whether nothing is left on.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The codes, in order: what opens the next line.
    pub(crate) fn render(&self) -> String {
        self.0.concat()
    }

    /// What is left on after `line`'s codes, in order.
    pub(crate) fn after(&mut self, line: &str) {
        for (at, _) in line.match_indices('\x1b') {
            let code = line[at..]
                .find('m')
                .map_or(&line[at..], |end| &line[at..=at + end]);
            self.take(code);
        }
    }

    /// One code: every parameter zero or empty is a full reset (`ESC[m`,
    /// `ESC[0m`, `ESC[00m`, `ESC[0;0m`, `ESC[;m`); leading ones reset
    /// first (`ESC[0;31m`); a partial close (`ESC[39m`) drops the codes
    /// that set only what it closes, and is kept itself only after a code
    /// it can't take apart.
    fn take(&mut self, code: &str) {
        let (reset, what) = change(code);
        if reset {
            self.0.clear();
        }
        match what {
            None => {}
            Some(Change::Set(slot)) => {
                self.0
                    .retain(|kept| change(kept).1 != Some(Change::Set(slot)));
                self.0.push(code.to_owned());
            }
            Some(Change::Close(closed)) => {
                self.0.retain(|kept| {
                    !matches!(change(kept).1, Some(Change::Set(slot)) if closed.contains(&slot))
                });
                if self
                    .0
                    .iter()
                    .any(|kept| change(kept).1 == Some(Change::Other))
                {
                    self.0.retain(|kept| kept != code);
                    self.0.push(code.to_owned());
                }
            }
            Some(Change::Other) => {
                self.0.retain(|kept| kept != code);
                self.0.push(code.to_owned());
            }
        }
    }
}

/// What one attribute of a line's look is: a code that sets it replaces
/// the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Foreground,
    Background,
    UnderlineColour,
    /// An effect by the parameter that sets it (1 bold, 4 underline, ...).
    Effect(u16),
}

/// What a code does past the reset its leading zeros make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Set(Slot),
    Close(&'static [Slot]),
    /// Several attributes at once, or one this doesn't know.
    Other,
}

/// Whether `code` resets first, and what it does after that (nothing for
/// a full reset). ECMA-48's SGR parameters, with the colour forms of
/// ITU T.416 (`38;5;n`, `38;2;r;g;b` and their colon forms).
fn change(code: &str) -> (bool, Option<Change>) {
    let params = code
        .strip_prefix("\x1b[")
        .and_then(|code| code.strip_suffix('m'))
        .unwrap_or_default();
    let parts: Vec<&str> = params.split(';').collect();
    let zeros = parts
        .iter()
        .take_while(|part| part.bytes().all(|b| b == b'0'))
        .count();
    let rest = &parts[zeros..];
    let number = |part: &str| part.split(':').next().and_then(|n| n.parse::<u16>().ok());
    let colour = |n| match n {
        38 => Some(Slot::Foreground),
        48 => Some(Slot::Background),
        58 => Some(Slot::UnderlineColour),
        _ => None,
    };
    let change = match rest {
        [] => None,
        [part] => Some(match number(part) {
            Some(30..=37 | 90..=97) => Change::Set(Slot::Foreground),
            Some(40..=47 | 100..=107) => Change::Set(Slot::Background),
            Some(n @ (38 | 48 | 58)) if part.contains(':') => {
                colour(n).map_or(Change::Other, Change::Set)
            }
            Some(n @ (1..=9 | 21 | 53)) => Change::Set(Slot::Effect(n)),
            Some(39) => Change::Close(&[Slot::Foreground]),
            Some(49) => Change::Close(&[Slot::Background]),
            Some(59) => Change::Close(&[Slot::UnderlineColour]),
            Some(22) => Change::Close(&[Slot::Effect(1), Slot::Effect(2)]),
            Some(23) => Change::Close(&[Slot::Effect(3)]),
            Some(24) => Change::Close(&[Slot::Effect(4), Slot::Effect(21)]),
            Some(25) => Change::Close(&[Slot::Effect(5), Slot::Effect(6)]),
            Some(27) => Change::Close(&[Slot::Effect(7)]),
            Some(28) => Change::Close(&[Slot::Effect(8)]),
            Some(29) => Change::Close(&[Slot::Effect(9)]),
            Some(55) => Change::Close(&[Slot::Effect(53)]),
            _ => Change::Other,
        }),
        [n, "5", _] | [n, "2", _, _, _] => Some(
            number(n)
                .and_then(colour)
                .map_or(Change::Other, Change::Set),
        ),
        _ => Some(Change::Other),
    };
    (zeros > 0, change)
}

/// The colour codes one of a child's pipes left on, carried from each of
/// its lines to the next: exec keeps one for stdout and one for stderr,
/// so a coloured block a child writes over several lines shows on each,
/// though each is a step output line of its own.
#[derive(Debug, Default)]
pub struct Carry(Open);

impl Carry {
    /// `line`, one line of the pipe, opened with the codes the lines
    /// before it left on, as [`DisplayText`] with colour makes it (only
    /// its SGRs, which the step's colour choice keeps or drops); as given
    /// when nothing is open and it holds no escape.
    #[must_use]
    pub fn line(&mut self, line: Vec<u8>) -> Vec<u8> {
        if self.0.is_empty() && !line.contains(&0x1b) {
            return line;
        }
        let text = DisplayText::from_bytes(&line, true);
        let mut shown = self.0.render();
        shown.push_str(text.as_str());
        self.0.after(text.as_str());
        shown.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left_on(lines: &[&str]) -> String {
        let mut open = Open::default();
        for line in lines {
            open.after(line);
        }
        open.render()
    }

    /// What a run of codes leaves on.
    #[test]
    fn the_codes_left_on() {
        assert_eq!(left_on(&["\x1b[31mred"]), "\x1b[31m");
        assert_eq!(left_on(&["\x1b[31mred\x1b[0m"]), "");
        assert_eq!(left_on(&["\x1b[31m", "\x1b[m"]), "");
        assert_eq!(left_on(&["\x1b[31m\x1b[0;4m"]), "\x1b[0;4m");
        assert_eq!(left_on(&["\x1b[4m\x1b[0;4m"]), "\x1b[0;4m");
        assert_eq!(left_on(&["\x1b[31m\x1b[4m\x1b[24m"]), "\x1b[31m");
        assert_eq!(left_on(&["\x1b[21m\x1b[24m"]), "");
        assert_eq!(left_on(&["\x1b[5m\x1b[6m\x1b[25m"]), "");
        assert_eq!(left_on(&["\x1b[3m\x1b[23m\x1b[7m\x1b[27m"]), "");
        assert_eq!(left_on(&["\x1b[8m\x1b[28m\x1b[9m\x1b[29m"]), "");
        assert_eq!(left_on(&["\x1b[53m\x1b[55m"]), "");
        assert_eq!(left_on(&["\x1b[58;5;1m\x1b[59m"]), "");
        assert_eq!(left_on(&["\x1b[38:2::1:2:3m\x1b[31m"]), "\x1b[31m");
        assert_eq!(left_on(&["\x1b[48:5:1m\x1b[101m"]), "\x1b[101m");
        assert_eq!(left_on(&["\x1b[38:9m\x1b[38:9m"]), "\x1b[38:9m");
        assert_eq!(left_on(&["\x1b[99;5;1m"]), "\x1b[99;5;1m");
        assert_eq!(left_on(&["\x1b[1;2;3m\x1b[39m"]), "\x1b[1;2;3m\x1b[39m");
        assert_eq!(left_on(&["\x1b[60m"]), "\x1b[60m");
    }

    /// A pipe's lines: what one leaves on opens the next; a line with no
    /// escape and nothing open is as given; a full reset ends the carry.
    #[test]
    fn a_pipes_carry_opens_its_next_line() {
        let mut carry = Carry::default();
        assert_eq!(carry.line(b"plain\t".to_vec()), b"plain\t");
        assert_eq!(carry.line(b"\x1b[31mone".to_vec()), b"\x1b[31mone");
        assert_eq!(carry.line(b"two".to_vec()), b"\x1b[31mtwo");
        assert_eq!(
            carry.line(b"three\x1b[0m after".to_vec()),
            b"\x1b[31mthree\x1b[0m after"
        );
        assert_eq!(carry.line(b"four".to_vec()), b"four");
        assert_eq!(
            carry.line(b"\x1b]0;title\x07five".to_vec()),
            b"five",
            "an escape other than an SGR goes, as on the screen"
        );
    }
}
