//! libcaca 0.99.beta20's "utf8" importer, `_import_ansi(cv, data, size,
//! 1)` and its `ansi_parse_grcm` (`caca/codec/text.c`; Copyright Sam
//! Hocevar, WTFPL-2): UTF-8 text with ECMA-48 control sequences, the SGR
//! colours kept as attributes, the cursor moves and erases acted on.
//!
//! Why not vte or anstyle-parse: they replace invalid UTF-8 with U+FFFD,
//! where libcaca reads such a byte as Latin-1, and their escape rules
//! aren't libcaca's (an OSC ends only at BEL, an incomplete sequence ends
//! the import, `ESC ( B` is skipped, a CSI over 100 bytes is skipped).

use super::charset::{is_fullwidth, utf8_to_utf32};
use super::{Canvas, TooLarge, colour};

/// `struct import`'s graphic rendition state.
#[derive(Debug, Default)]
struct Rendition {
    fg: u8,
    bg: u8,
    dfg: u8,
    dbg: u8,
    bold: bool,
    negative: bool,
    concealed: bool,
}

impl Rendition {
    /// `ansi_parse_grcm`: the SGR parameters, then the effective colours
    /// set on the canvas. The renditions libcaca records but never draws
    /// (faint, italics, underline, blink, strike, proportional) change
    /// nothing here.
    fn apply(&mut self, cv: &mut Canvas, params: &[u32]) {
        const ANSI2CACA: [u8; 8] = [
            colour::BLACK,
            colour::RED,
            colour::GREEN,
            colour::BROWN,
            colour::BLUE,
            colour::MAGENTA,
            colour::CYAN,
            colour::LIGHTGRAY,
        ];
        let base = |n: u32, from: u32| ANSI2CACA[usize::try_from(n - from).unwrap_or(0) & 7];
        for &p in params {
            match p {
                30..=37 => self.fg = base(p, 30),
                40..=47 => self.bg = base(p, 40),
                90..=97 => self.fg = base(p, 90) + 8,
                100..=107 => self.bg = base(p, 100) + 8,
                0 => {
                    self.fg = self.dfg;
                    self.bg = self.dbg;
                    self.bold = false;
                    self.negative = false;
                    self.concealed = false;
                }
                1 => self.bold = true,
                7 => self.negative = true,
                8 => self.concealed = true,
                22 => self.bold = false,
                27 => self.negative = false,
                28 => self.concealed = false,
                39 => self.fg = self.dfg,
                49 => self.bg = self.dbg,
                _ => {}
            }
        }
        let (mut efg, ebg) = if self.concealed {
            (colour::TRANSPARENT, colour::TRANSPARENT)
        } else if self.negative {
            (self.bg, self.fg)
        } else {
            (self.fg, self.bg)
        };
        if !self.concealed && self.bold {
            if efg < 8 {
                efg += 8;
            } else if efg == colour::DEFAULT {
                efg = colour::WHITE;
            }
        }
        cv.set_color_ansi(efg, ebg);
    }
}

/// The importer's state: the cursor, its saved copy, the canvas's size as
/// the import sees it and whether it may grow, the attribute erases use,
/// and the graphic rendition.
#[derive(Debug)]
struct Importer {
    x: i32,
    y: i32,
    saved: (i32, i32),
    width: i32,
    height: i32,
    grow_wide: bool,
    grow_tall: bool,
    clearattr: u32,
    im: Rendition,
    /// Cells the erases have touched (sb's budget, toilet spec, "Limits").
    work: usize,
}

/// What a control sequence's bytes hold: the offsets of its parameter
/// bytes, its intermediate bytes and its final byte (ECMA-48 5.4).
struct Csi {
    inter: usize,
    fin: usize,
}

const SPACE: u32 = 0x20;

/// The most cells the erases of one import may touch: 16 canvases of
/// [`MAX_CELLS`](super::MAX_CELLS).
const MAX_WORK: usize = 16 * super::MAX_CELLS;

/// The farthest the cursor goes: no canvas is wider or taller, so a
/// move past it can't draw, and the arithmetic stays far from `i32`'s
/// edge.
fn clamp_pos(v: i32) -> i32 {
    v.clamp(0, i32::try_from(super::MAX_CELLS).unwrap_or(i32::MAX))
}

/// Imports `data` into `cv` from its cursor, growing a canvas whose width
/// or height is zero (and wrapping lines on one whose width isn't), as
/// `_import_ansi` does in its UTF-8 mode. The cursor is left where the
/// text ended. An incomplete escape sequence ends the import there, as
/// upstream's "wait until the next try".
pub(crate) fn utf8(cv: &mut Canvas, data: &[u8]) -> Result<(), TooLarge> {
    let mut st = Importer {
        x: cv.cursor.0,
        y: cv.cursor.1,
        saved: (0, 0),
        width: cv.width(),
        height: cv.height(),
        grow_wide: cv.width() == 0,
        grow_tall: cv.height() == 0,
        clearattr: 0,
        work: 0,
        im: Rendition {
            fg: colour::DEFAULT,
            bg: colour::TRANSPARENT,
            dfg: colour::DEFAULT,
            dbg: colour::TRANSPARENT,
            ..Rendition::default()
        },
    };
    cv.set_color_ansi(st.im.dfg, st.im.dbg);
    st.clearattr = cv.get_attr(-1, -1);
    st.im.apply(cv, &[0]);

    let size = data.len();
    let mut pos = 0;
    while pos < size {
        let at = |k: usize| data.get(pos + k).copied().unwrap_or(0);
        let byte = at(0);
        let mut skip = 1;
        let mut glyph = None;
        match byte {
            b'\r' => st.x = 0,
            b'\n' => {
                st.x = 0;
                st.y += 1;
            }
            b'\t' => st.x = (st.x + 8) & !7,
            0x08 => st.x = (st.x - 1).max(0),
            0x1b if pos + 2 >= size => break,
            0x1b if at(1) == b'(' && at(2) == b'B' => skip += 2,
            0x1b if at(1) == b'[' => {
                let Some(csi) = scan_csi(data, pos) else {
                    break;
                };
                skip += csi.fin;
                st.control(cv, &data[pos..], &csi)?;
            }
            0x1b if at(1) == b']' => {
                let Some(fin) = scan_osc(data, pos) else {
                    break;
                };
                skip += fin;
            }
            0x0c if pos + 1 < size && at(1) == b'\n' => {
                // A new frame, made current, holding this one's cells: what
                // toilet reads afterwards is this canvas, the cursor at the
                // origin (see the module's note).
                st.x = 0;
                st.y = 0;
                skip += 1;
            }
            _ => {
                let (decoded, bytes) = utf8_to_utf32(&data[pos..size.min(pos + 6)]);
                if bytes == 0 {
                    glyph = Some(u32::from(byte));
                } else {
                    glyph = Some(decoded);
                    skip += bytes - 1;
                }
            }
        }
        st.place(cv, glyph)?;
        pos += skip;
    }

    if st.grow_tall && st.y > st.height {
        let kept = cv.curattr();
        cv.set_attr(st.clearattr);
        cv.resize(st.width, st.y)?;
        cv.set_attr(kept);
    }
    cv.cursor = (st.x, st.y);
    Ok(())
}

/// A control sequence at `pos` (ESC `[`): its offsets, or `None` when its
/// final byte isn't there yet or isn't one.
fn scan_csi(data: &[u8], pos: usize) -> Option<Csi> {
    let at = |k: usize| data.get(pos + k).copied().unwrap_or(0);
    let size = data.len();
    let mut inter = 2;
    while pos + inter < size && (0x30..=0x3f).contains(&at(inter)) {
        inter += 1;
    }
    let mut fin = inter;
    while pos + fin < size && (0x20..=0x2f).contains(&at(fin)) {
        fin += 1;
    }
    if pos + fin >= size || !(0x40..=0x7e).contains(&at(fin)) {
        return None;
    }
    Some(Csi { inter, fin })
}

/// An operating system command at `pos` (ESC `]`, digits, `;`, text,
/// BEL): the offset of its BEL, or `None` when it isn't complete.
fn scan_osc(data: &[u8], pos: usize) -> Option<usize> {
    let at = |k: usize| data.get(pos + k).copied().unwrap_or(0);
    let size = data.len();
    let mut semicolon = 2;
    while pos + semicolon < size && at(semicolon).is_ascii_digit() {
        semicolon += 1;
    }
    if pos + semicolon >= size || at(semicolon) != b';' {
        return None;
    }
    let mut fin = semicolon + 1;
    while pos + fin < size && at(fin) >= 0x20 {
        fin += 1;
    }
    (pos + fin < size && at(fin) == 0x07).then_some(fin)
}

impl Importer {
    /// A control sequence's effect, `seq` starting at its ESC.
    fn control(&mut self, cv: &mut Canvas, seq: &[u8], csi: &Csi) -> Result<(), TooLarge> {
        let param = 2;
        // A private sequence, or a suspiciously long one, is skipped.
        if (param < csi.inter && seq[param] >= 0x3c) || csi.fin - param > 100 {
            return Ok(());
        }
        let mut params: Vec<u32> = Vec::new();
        if param < csi.inter {
            params.push(0);
            for &digit in &seq[param..csi.inter] {
                if digit == b';' {
                    params.push(0);
                } else if digit.is_ascii_digit()
                    && let Some(last) = params.last_mut()
                {
                    *last = last.wrapping_mul(10).wrapping_add(u32::from(digit - b'0'));
                }
            }
        }
        let count = params.len();
        let arg = |n: usize| i32::try_from(params.get(n).copied().unwrap_or(0)).unwrap_or(i32::MAX);
        let first_or_one = if count > 0 { arg(0) } else { 1 };
        let cells = |n: i32| usize::try_from(n.max(0)).unwrap_or(0);
        self.work = self.work.saturating_add(match seq[csi.fin] {
            b'J' => cells(self.width).saturating_mul(cells(self.height)),
            b'K' | b'P' => cells(self.width),
            b'X' => cells(arg(0)).min(cells(self.width)),
            _ => 0,
        });
        if self.work > MAX_WORK {
            return Err(TooLarge);
        }
        match seq[csi.fin] {
            b'H' | b'f' => {
                self.x = if count > 1 && arg(1) > 0 {
                    arg(1) - 1
                } else {
                    0
                };
                self.y = if count > 0 && arg(0) > 0 {
                    arg(0) - 1
                } else {
                    0
                };
            }
            b'A' => self.y = (self.y - first_or_one).max(0),
            b'B' => self.y = self.y.saturating_add(first_or_one),
            b'C' => self.x = self.x.saturating_add(first_or_one),
            b'D' => self.x = (self.x - first_or_one).max(0),
            b'G' => {
                self.x = if count > 0 && arg(0) > 0 {
                    arg(0) - 1
                } else {
                    0
                }
            }
            b'd' => {
                self.y = if count > 0 && arg(0) > 0 {
                    arg(0) - 1
                } else {
                    0
                }
            }
            b'J' => self.erase_page(cv, if count == 0 { 0 } else { arg(0) }),
            b'K' => self.erase_line(cv, if count == 0 { 0 } else { arg(0) }),
            b'P' => {
                let n = if count == 0 || arg(0) == 0 { 1 } else { arg(0) };
                let mut j: i32 = 0;
                while j.saturating_add(n) < self.width {
                    let ch = cv.get_char(j + n, self.y);
                    cv.put_char(j, self.y, ch);
                    // Read after the put, as upstream's arguments are: a
                    // fullwidth character put at j takes j + 1 in the
                    // current attribute, which may be the cell read.
                    let attr = cv.get_attr(j + n, self.y);
                    cv.put_attr(j, self.y, attr);
                    j += 1;
                }
            }
            b'X' if count > 0 && arg(0) > 0 => {
                let kept = cv.curattr();
                cv.set_attr(self.clearattr);
                cv.draw_hline(self.x, self.x.saturating_add(arg(0) - 1), self.y, SPACE);
                cv.set_attr(kept);
            }
            b'm' => {
                if count > 0 {
                    self.im.apply(cv, &params);
                } else {
                    self.im.apply(cv, &[0]);
                }
            }
            b's' => self.saved = (self.x, self.y),
            b'u' => (self.x, self.y) = self.saved,
            _ => {}
        }
        self.x = clamp_pos(self.x);
        self.y = clamp_pos(self.y);
        Ok(())
    }

    /// ED, in the clear attribute (upstream passes `fill_box` the corner
    /// as a size, which is kept).
    fn erase_page(&self, cv: &mut Canvas, mode: i32) {
        let kept = cv.curattr();
        cv.set_attr(self.clearattr);
        let (w, h) = (self.width, self.height);
        match mode {
            0 => {
                cv.draw_hline(self.x, w, self.y, SPACE);
                cv.fill_box(0, self.y + 1, w - 1, h - 1, SPACE);
            }
            1 => {
                cv.fill_box(0, 0, w - 1, self.y - 1, SPACE);
                cv.draw_hline(0, self.x, self.y, SPACE);
            }
            2 => cv.fill_box(0, 0, w - 1, h - 1, SPACE),
            _ => {}
        }
        cv.set_attr(kept);
    }

    /// EL, in the current attribute.
    fn erase_line(&self, cv: &mut Canvas, mode: i32) {
        match mode {
            0 => cv.draw_hline(self.x, self.width, self.y, SPACE),
            1 => cv.draw_hline(0, self.x, self.y, SPACE),
            2 if self.x < self.width => cv.draw_hline(self.x, self.width - 1, self.y, SPACE),
            _ => {}
        }
    }

    /// The canvas grown (or the line wrapped, or the rows scrolled) to
    /// take the cursor, then the character put there if there is one.
    fn place(&mut self, cv: &mut Canvas, glyph: Option<u32>) -> Result<(), TooLarge> {
        let wide = match glyph {
            Some(ch) if is_fullwidth(ch) => 2,
            Some(_) => 1,
            None => 0,
        };
        while self.x.saturating_add(wide) > self.width {
            if self.grow_wide {
                let kept = cv.curattr();
                cv.set_attr(self.clearattr);
                self.width = self.x + wide;
                cv.resize(self.width, self.height)?;
                cv.set_attr(kept);
            } else if self.width > 0 {
                self.x -= self.width;
                self.y += 1;
            } else {
                // A canvas of width zero that may not grow can't take the
                // character; upstream loops here forever.
                return Err(TooLarge);
            }
        }
        if self.y >= self.height {
            let kept = cv.curattr();
            cv.set_attr(self.clearattr);
            if self.grow_tall {
                self.height = self.y + 1;
                cv.resize(self.width, self.height)?;
            } else {
                // Scrolling: toilet's canvases always grow, so this never
                // runs for it; kept for the importer's whole contract.
                let lines = (self.y - self.height) + 1;
                scroll(cv, lines);
                self.y -= lines;
            }
            cv.set_attr(kept);
        }
        if let Some(ch) = glyph {
            cv.put_char(self.x, self.y, ch);
            self.x += wide;
        }
        Ok(())
    }
}

/// The importer's scroll: rows move up by `lines`, the bottom filled with
/// spaces.
fn scroll(cv: &mut Canvas, lines: i32) {
    let (w, h) = (cv.width(), cv.height());
    for j in 0..h - lines {
        for x in 0..w {
            let (c, a) = (cv.get_char(x, j + lines), cv.get_attr(x, j + lines));
            cv.put_char(x, j, c);
            cv.put_attr(x, j, a);
        }
    }
    cv.fill_box(0, h - lines, w, lines, SPACE);
}

#[cfg(test)]
mod tests {
    use super::super::attr_fg;
    use super::*;

    fn imported(data: &[u8]) -> Canvas {
        let mut cv = Canvas::new(0, 0).unwrap();
        utf8(&mut cv, data).unwrap();
        cv
    }

    fn row(cv: &Canvas, y: i32) -> String {
        (0..cv.width())
            .map(|x| char::from_u32(cv.get_char(x, y)).unwrap_or('#'))
            .collect()
    }

    #[test]
    fn text_grows_the_canvas() {
        let cv = imported(b"ab\ncde");
        assert_eq!((cv.width(), cv.height()), (3, 2));
        assert_eq!(row(&cv, 0), "ab ");
        assert_eq!(row(&cv, 1), "cde");
    }

    #[test]
    fn tabs_move_to_the_next_multiple_of_eight() {
        let cv = imported(b"a\tb");
        assert_eq!(cv.width(), 9);
        assert_eq!(cv.get_char(8, 0), u32::from('b'));
    }

    #[test]
    fn sgr_colours_the_cells() {
        let cv = imported(b"\x1b[31mx\x1b[0my");
        assert_eq!(attr_fg(cv.get_attr(0, 0)), colour::RED);
        assert_eq!(attr_fg(cv.get_attr(1, 0)), colour::DEFAULT);
        let bold = imported(b"\x1b[1;32mx");
        assert_eq!(attr_fg(bold.get_attr(0, 0)), colour::LIGHTGREEN);
    }

    #[test]
    fn an_incomplete_sequence_ends_the_import() {
        let cv = imported(b"ab\x1b[3");
        assert_eq!(row(&cv, 0), "ab");
    }

    #[test]
    fn invalid_utf8_reads_as_latin1() {
        let cv = imported(b"a\xffb");
        assert_eq!(cv.get_char(1, 0), 0xff);
    }

    /// The erases may touch sixteen canvases' worth of cells
    /// ([`MAX_WORK`]): over a whole canvas's worth is still drawn.
    #[test]
    fn erases_past_one_canvas_of_cells_are_drawn() {
        let mut data = b"\x1b[4096Gx".to_vec();
        data.extend(b"\x1b[2J".repeat(1100));
        data.push(b'y');
        let cv = imported(&data);
        const { assert!(1100 * 4096 > super::super::MAX_CELLS) };
        assert_eq!(cv.get_char(4096, 0), u32::from('y'));
    }

    /// DCH over fullwidth characters in colours, as libcaca colours the
    /// cells (the golden case of the same input): the attribute is read
    /// after the character is put.
    #[test]
    fn a_deleted_fullwidth_character_takes_the_colour_read_after_its_put() {
        let cv = imported("\x1b[31m日\x1b[32m本\x1b[33mx\x1b[3D\x1b[P".as_bytes());
        let fg: Vec<u8> = (0..5).map(|x| attr_fg(cv.get_attr(x, 0))).collect();
        assert_eq!(
            fg,
            [
                colour::RED,
                colour::BROWN,
                colour::GREEN,
                colour::BROWN,
                colour::BROWN
            ]
        );
        assert_eq!(row(&cv, 0), "   xx");
    }

    #[test]
    fn the_cursor_moves_and_erases() {
        assert_eq!(row(&imported(b"ab\x1b[2Dc"), 0), "cb");
        assert_eq!(row(&imported(b"abcdef\x1b[3D\x1b[K"), 0), "abc   ");
    }
}
