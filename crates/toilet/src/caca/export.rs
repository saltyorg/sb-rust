//! libcaca 0.99.beta20's text exporters, `_export_utf8` and `_export_ansi`
//! (`caca/codec/text.c`; Copyright Sam Hocevar, WTFPL-2): the formats that
//! draw to a terminal.

use std::io::Write as _;

use super::charset::{utf32_to_cp437, utf32_to_utf8};
use super::{Canvas, MAGIC_FULLWIDTH, attr_bg, attr_fg, colour};

/// The exporters' palette: libcaca's colour numbers to ANSI's.
const PALETTE: [u8; 16] = [0, 4, 2, 6, 1, 5, 3, 7, 8, 12, 10, 14, 9, 13, 11, 15];

/// `_export_utf8`: each row's cells, an SGR sequence where the colours
/// change, a reset at the row's end when one was set, then `\n` (or
/// `\r\n` with `cr`, the `utf8cr` format). Stops after the row that takes
/// `out` past `limit` (toilet spec, "Limits").
pub(crate) fn utf8(cv: &Canvas, cr: bool, out: &mut Vec<u8>, limit: usize) {
    for y in 0..cv.height() {
        if out.len() > limit {
            return;
        }
        let (chars, attrs) = cv.row(y);
        let (mut last_fore, mut last_back) = (0x10, 0x10);
        for (&ch, &attr) in chars.iter().zip(attrs) {
            if ch == MAGIC_FULLWIDTH {
                continue;
            }
            let (fore, back) = (attr_fg(attr), attr_bg(attr));
            let fg = if fore < 0x10 {
                PALETTE[usize::from(fore)]
            } else {
                0x10
            };
            let bg = if back < 0x10 {
                PALETTE[usize::from(back)]
            } else {
                0x10
            };
            if fg != last_fore || bg != last_back {
                out.extend_from_slice(b"\x1b[0");
                if fg < 8 {
                    let _ = write!(out, ";3{fg}");
                } else if fg < 16 {
                    let _ = write!(out, ";1;3{};9{}", fg - 8, fg - 8);
                }
                if bg < 8 {
                    let _ = write!(out, ";4{bg}");
                } else if bg < 16 {
                    let _ = write!(out, ";5;4{};10{}", bg - 8, bg - 8);
                }
                out.push(b'm');
            }
            utf32_to_utf8(out, ch);
            last_fore = fg;
            last_back = bg;
        }
        if last_fore != 0x10 || last_back != 0x10 {
            out.extend_from_slice(b"\x1b[0m");
        }
        out.extend_from_slice(if cr { b"\r\n" } else { b"\n" });
    }
}

/// `_export_ansi`: CP437 bytes with ANSI colours, the colour sequence
/// carried across rows of exactly 80 cells (`\x1b[s\n\x1b[u`) and reset
/// after any other. Stops as `utf8` does.
pub(crate) fn ansi(cv: &Canvas, out: &mut Vec<u8>, limit: usize) {
    // C's `uint8_t prevfg = -1`: 255, which no colour equals.
    let (mut last_fore, mut last_back) = (u8::MAX, u8::MAX);
    for y in 0..cv.height() {
        if out.len() > limit {
            return;
        }
        let (chars, attrs) = cv.row(y);
        for (&ch, &attr) in chars.iter().zip(attrs) {
            let (fore, back) = (attr_fg(attr), attr_bg(attr));
            let fg = if fore < 0x10 {
                PALETTE[usize::from(fore)]
            } else {
                colour::LIGHTGRAY
            };
            let bg = if back < 0x10 {
                PALETTE[usize::from(back)]
            } else {
                colour::BLACK
            };
            let ch = if ch == MAGIC_FULLWIDTH {
                u32::from(b'?')
            } else {
                ch
            };
            if fg != last_fore || bg != last_back {
                out.extend_from_slice(b"\x1b[0;");
                let _ = match (fg < 8, bg < 8) {
                    (true, true) => write!(out, "3{fg};4{bg}m"),
                    (true, false) => write!(out, "5;3{fg};4{}m", bg - 8),
                    (false, true) => write!(out, "1;3{};4{bg}m", fg - 8),
                    (false, false) => write!(out, "5;1;3{};4{}m", fg - 8, bg - 8),
                };
            }
            out.push(utf32_to_cp437(ch));
            last_fore = fg;
            last_back = bg;
        }
        if cv.width() == 80 {
            out.extend_from_slice(b"\x1b[s\n\x1b[u");
        } else {
            out.extend_from_slice(b"\x1b[0m\r\n");
            last_fore = u8::MAX;
            last_back = u8::MAX;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_cells_export_without_escapes() {
        let mut cv = Canvas::new(2, 1).unwrap();
        cv.put_char(0, 0, u32::from('a'));
        cv.put_char(1, 0, 0xe9);
        let mut out = Vec::new();
        utf8(&cv, false, &mut out, usize::MAX);
        assert_eq!(out, "aé\n".as_bytes());
        out.clear();
        utf8(&cv, true, &mut out, usize::MAX);
        assert_eq!(out, "aé\r\n".as_bytes());
    }

    #[test]
    fn colours_export_as_sgr() {
        let mut cv = Canvas::new(2, 1).unwrap();
        cv.set_color_ansi(colour::YELLOW, colour::TRANSPARENT);
        cv.put_char(0, 0, u32::from('a'));
        let mut out = Vec::new();
        utf8(&cv, false, &mut out, usize::MAX);
        assert_eq!(out, b"\x1b[0;1;33;93ma\x1b[0m \n");
        out.clear();
        ansi(&cv, &mut out, usize::MAX);
        assert_eq!(out, b"\x1b[0;1;33;40ma\x1b[0;37;40m \x1b[0m\r\n");
    }
}
