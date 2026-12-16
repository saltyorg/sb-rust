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

/// Cap on unrecognised SGR parameters kept in [`Open`] so adversarial or
/// unknown escape streams cannot grow carried state without bound.
const MAX_OTHER: usize = 8;

/// What one attribute of a line's look is: a parameter that sets it replaces
/// the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Foreground,
    Background,
    UnderlineColour,
    /// An effect by the parameter that sets it (1 bold, 4 underline, ...).
    Effect(u16),
}

/// Classification of an entry stored in [`Open`], cached at insertion so
/// subsequent SGRs never re-parse kept codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Slot(Slot),
    /// An unrecognised SGR parameter kept verbatim (bounded by [`MAX_OTHER`]).
    Other,
}

/// The SGR codes a run of lines has left on since its last full reset:
/// each attribute slot's latest code, plus at most [`MAX_OTHER`] unrecognised
/// parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Open(Vec<(Entry, String)>);

impl Open {
    /// Whether nothing is left on.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The codes, in order: what opens the next line.
    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        for (_, code) in &self.0 {
            out.push_str(code);
        }
        out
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

    /// Parse one SGR sequence's semicolon-separated parameters in order
    /// (ECMA-48 SGR plus ITU T.416 `38`/`48`/`58` extended colours in both
    /// semicolon and colon forms).
    fn take(&mut self, code: &str) {
        let Some(params) = code
            .strip_prefix("\x1b[")
            .and_then(|rest| rest.strip_suffix('m'))
        else {
            return;
        };
        let parts: Vec<&str> = params.split(';').collect();
        let mut i = 0;
        while i < parts.len() {
            let part = parts[i];
            if is_reset_param(part) {
                self.0.clear();
                i += 1;
                continue;
            }
            let first = part.split(':').next().and_then(|n| n.parse::<u16>().ok());
            match first {
                Some(30..=37 | 90..=97) if !part.contains(':') => {
                    self.set_slot(Slot::Foreground, format!("\x1b[{part}m"));
                    i += 1;
                }
                Some(40..=47 | 100..=107) if !part.contains(':') => {
                    self.set_slot(Slot::Background, format!("\x1b[{part}m"));
                    i += 1;
                }
                Some(n @ (38 | 48 | 58)) => {
                    i += self.take_extended_colour(n, &parts[i..]);
                }
                Some(n @ (1..=9 | 21 | 53)) => {
                    self.set_slot(Slot::Effect(n), format!("\x1b[{part}m"));
                    i += 1;
                }
                Some(n) if closed_slots(n).is_some() => {
                    if let Some(slots) = closed_slots(n) {
                        self.close_slots(slots);
                    }
                    i += 1;
                }
                _ => {
                    self.push_other(format!("\x1b[{part}m"));
                    i += 1;
                }
            }
        }
    }

    fn take_extended_colour(&mut self, n: u16, rest: &[&str]) -> usize {
        let part = rest[0];
        let Some(slot) = colour_slot(n) else {
            self.push_other(format!("\x1b[{part}m"));
            return 1;
        };
        if part.contains(':') {
            self.set_slot(slot, format!("\x1b[{part}m"));
            1
        } else if rest.get(1) == Some(&"5") && rest.len() >= 3 {
            self.set_slot(slot, format!("\x1b[{};5;{}m", rest[0], rest[2]));
            3
        } else if rest.get(1) == Some(&"2") && rest.len() >= 5 {
            self.set_slot(
                slot,
                format!("\x1b[{};2;{};{};{}m", rest[0], rest[2], rest[3], rest[4]),
            );
            5
        } else {
            self.push_other(format!("\x1b[{part}m"));
            1
        }
    }

    fn set_slot(&mut self, slot: Slot, seq: String) {
        self.0.retain(|(entry, _)| *entry != Entry::Slot(slot));
        self.0.push((Entry::Slot(slot), seq));
    }

    fn close_slots(&mut self, closed: &[Slot]) {
        self.0
            .retain(|(entry, _)| !matches!(entry, Entry::Slot(slot) if closed.contains(slot)));
    }

    fn push_other(&mut self, seq: String) {
        self.0
            .retain(|(entry, kept)| !(*entry == Entry::Other && *kept == seq));
        let other_count = self
            .0
            .iter()
            .filter(|(entry, _)| *entry == Entry::Other)
            .count();
        if other_count >= MAX_OTHER
            && let Some(pos) = self.0.iter().position(|(entry, _)| *entry == Entry::Other)
        {
            self.0.remove(pos);
        }
        self.0.push((Entry::Other, seq));
    }
}

/// Whether one SGR parameter resets all attributes (`""`, `"0"`, `"00"`, or
/// colon-subparameter form whose primary parameter is zero/empty like `"0:0"`).
fn is_reset_param(part: &str) -> bool {
    let head = part.split(':').next().unwrap_or("");
    head.bytes().all(|b| b == b'0')
}

fn colour_slot(n: u16) -> Option<Slot> {
    match n {
        38 => Some(Slot::Foreground),
        48 => Some(Slot::Background),
        58 => Some(Slot::UnderlineColour),
        _ => None,
    }
}

fn closed_slots(n: u16) -> Option<&'static [Slot]> {
    match n {
        39 => Some(&[Slot::Foreground]),
        49 => Some(&[Slot::Background]),
        59 => Some(&[Slot::UnderlineColour]),
        22 => Some(&[Slot::Effect(1), Slot::Effect(2)]),
        23 => Some(&[Slot::Effect(3)]),
        24 => Some(&[Slot::Effect(4), Slot::Effect(21)]),
        25 => Some(&[Slot::Effect(5), Slot::Effect(6)]),
        27 => Some(&[Slot::Effect(7)]),
        28 => Some(&[Slot::Effect(8)]),
        29 => Some(&[Slot::Effect(9)]),
        55 => Some(&[Slot::Effect(53)]),
        _ => None,
    }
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
    /// when nothing is open and it holds no escape (7-bit ESC or UTF-8 8-bit
    /// C1 CSI prefix `0xc2`).
    #[must_use]
    pub fn line(&mut self, line: Vec<u8>) -> Vec<u8> {
        if self.0.is_empty() && !line.contains(&0x1b) && !line.contains(&0xc2) {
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
        assert_eq!(left_on(&["\x1b[31m\x1b[0;4m"]), "\x1b[4m");
        assert_eq!(left_on(&["\x1b[4m\x1b[0;4m"]), "\x1b[4m");
        assert_eq!(left_on(&["\x1b[31;0m"]), "");
        assert_eq!(left_on(&["\x1b[31;m"]), "");
        assert_eq!(left_on(&["\x1b[31m\x1b[0:0m"]), "");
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
        assert_eq!(left_on(&["\x1b[38m\x1b[31m"]), "\x1b[38m\x1b[31m");
        assert_eq!(left_on(&["\x1b[99;5;1m"]), "\x1b[99m\x1b[5m\x1b[1m");
        assert_eq!(left_on(&["\x1b[1;31m\x1b[39m"]), "\x1b[1m");
        assert_eq!(left_on(&["\x1b[1;31m\x1b[22m"]), "\x1b[31m");
        assert_eq!(left_on(&["\x1b[60m"]), "\x1b[60m");
    }

    /// Distinct compound SGRs and unknown SGRs stay bounded rather than
    /// accumulating without limit.
    #[test]
    fn compound_and_unknown_sgrs_stay_bounded() {
        let mut open = Open::default();
        for n in 0..200 {
            open.after(&format!("\x1b[1;38;5;{n}m"));
        }
        assert_eq!(open.render(), "\x1b[1m\x1b[38;5;199m");

        let mut unknown = Open::default();
        for n in 60..80 {
            unknown.after(&format!("\x1b[{n}m"));
        }
        assert_eq!(unknown.0.len(), MAX_OTHER);
    }

    /// A pipe's lines: what one leaves on opens the next (including 8-bit CSI
    /// `\u{9b}`); a line with no escape and nothing open is as given; a full
    /// reset ends the carry.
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
        assert_eq!(carry.line("\u{9b}41mred".into()), b"\x1b[41mred");
        assert_eq!(carry.line(b"still red".to_vec()), b"\x1b[41mstill red");
    }
}
