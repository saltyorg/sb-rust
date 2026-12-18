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
mod tests;
