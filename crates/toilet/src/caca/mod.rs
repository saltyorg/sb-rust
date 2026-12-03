//! The parts of libcaca 0.99.beta20 (Copyright Sam Hocevar, WTFPL-2) that
//! toilet draws with: the canvas (`caca/canvas.c`, `caca/string.c`,
//! `caca/attr.c`, `caca/box.c`, the horizontal case of `caca/line.c`) and,
//! in the submodules, the character sets, the font files, `FIGfont`s, the
//! UTF-8 importer and the exporters, and the transforms.
//!
//! One frame only: toilet never asks for another. The importer's form
//! feed, which would add a frame and make it current, is read in
//! `import.rs` as what toilet then sees: the current content, the cursor
//! back at the origin.
//!
//! Coordinates are C's `int`, kept as `i32`, with upstream's clipping
//! checks; the cells are addressed through [`Canvas::index`], which
//! refuses anything outside.

pub(crate) mod charset;
pub(crate) mod export;
pub(crate) mod figfont;
pub(crate) mod file;
pub(crate) mod import;
mod tables;
pub(crate) mod transform;

use charset::is_fullwidth;

/// `CACA_MAGIC_FULLWIDTH`: the right half of a fullwidth character.
pub(crate) const MAGIC_FULLWIDTH: u32 = 0x000f_fffe;

/// The most cells a canvas may hold (toilet spec, "Limits").
pub(crate) const MAX_CELLS: usize = 4_194_304;

/// libcaca's ANSI colours (`caca.h`).
pub(crate) mod colour {
    pub(crate) const BLACK: u8 = 0x00;
    pub(crate) const BLUE: u8 = 0x01;
    pub(crate) const GREEN: u8 = 0x02;
    pub(crate) const RED: u8 = 0x04;
    pub(crate) const MAGENTA: u8 = 0x05;
    pub(crate) const BROWN: u8 = 0x06;
    pub(crate) const CYAN: u8 = 0x03;
    pub(crate) const LIGHTGRAY: u8 = 0x07;
    pub(crate) const DARKGRAY: u8 = 0x08;
    pub(crate) const LIGHTBLUE: u8 = 0x09;
    pub(crate) const LIGHTGREEN: u8 = 0x0a;
    pub(crate) const LIGHTCYAN: u8 = 0x0b;
    pub(crate) const LIGHTRED: u8 = 0x0c;
    pub(crate) const LIGHTMAGENTA: u8 = 0x0d;
    pub(crate) const YELLOW: u8 = 0x0e;
    pub(crate) const WHITE: u8 = 0x0f;
    pub(crate) const DEFAULT: u8 = 0x10;
    pub(crate) const TRANSPARENT: u8 = 0x20;
}

/// A canvas, or a request to resize one, past [`MAX_CELLS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TooLarge;

/// A libcaca canvas: characters and attributes, the current attribute,
/// the importer's cursor and the blit handle.
#[derive(Debug, Clone)]
pub(crate) struct Canvas {
    width: i32,
    height: i32,
    /// The cells, `stride` to a row (see [`Canvas::resize`]).
    chars: Vec<u32>,
    attrs: Vec<u32>,
    stride: usize,
    curattr: u32,
    /// The frame's cursor, where the next import starts (`frames[].x`).
    pub(crate) cursor: (i32, i32),
    handle: (i32, i32),
}

/// `caca_set_color_ansi`'s packing.
pub(crate) fn ansi_attr(fg: u8, bg: u8) -> u32 {
    (u32::from(bg | 0x40) << 18) | (u32::from(fg | 0x40) << 4)
}

/// `attr.c`'s `ansitab14`: the 16 colours in libcaca's 14-bit ARGB.
const ANSITAB14: [u16; 16] = [
    0x3800, 0x3805, 0x3850, 0x3855, 0x3d00, 0x3d05, 0x3d28, 0x3d55, 0x3aaa, 0x3aaf, 0x3afa, 0x3aff,
    0x3faa, 0x3faf, 0x3ffa, 0x3fff,
];

/// `attr.c`'s `nearest_ansi`.
fn nearest_ansi(argb14: u32) -> u8 {
    let low = charset::low_byte(argb14);
    if argb14 < (0x10 | 0x40) {
        return low ^ 0x40;
    }
    if argb14 == u32::from(colour::DEFAULT | 0x40)
        || argb14 == u32::from(colour::TRANSPARENT | 0x40)
    {
        return low ^ 0x40;
    }
    if argb14 < 0x0fff {
        return colour::TRANSPARENT;
    }
    let mut best = colour::DEFAULT;
    let mut dist = 0x3fff;
    for (i, &tab) in (0u8..).zip(ANSITAB14.iter()) {
        let tab = u32::from(tab);
        let d = [(7, 7), (3, 3)]
            .iter()
            .map(|&(a, b)| ((tab >> a) & 0xf).abs_diff((argb14 >> b) & 0xf).pow(2))
            .sum::<u32>()
            + ((tab << 1) & 0xf).abs_diff((argb14 << 1) & 0xf).pow(2);
        if d < dist {
            dist = d;
            best = i;
        }
    }
    best
}

/// `caca_attr_to_ansi_fg`.
pub(crate) fn attr_fg(attr: u32) -> u8 {
    nearest_ansi((attr >> 4) & 0x3fff)
}

/// `caca_attr_to_ansi_bg`.
pub(crate) fn attr_bg(attr: u32) -> u8 {
    nearest_ansi(attr >> 18)
}

/// Whether a canvas of `w` by `h` is within [`MAX_CELLS`]. A row's width
/// counts even with no rows, so the filters' size arithmetic stays far
/// from i32's edge.
pub(crate) fn within_limit(w: usize, h: usize) -> bool {
    w.max(1)
        .checked_mul(h)
        .is_some_and(|cells| cells <= MAX_CELLS)
        && w <= MAX_CELLS
}

impl Canvas {
    /// `caca_create_canvas`: spaces in the default colours.
    pub(crate) fn new(width: i32, height: i32) -> Result<Self, TooLarge> {
        let mut canvas = Self {
            width: 0,
            height: 0,
            chars: Vec::new(),
            attrs: Vec::new(),
            stride: 0,
            curattr: ansi_attr(colour::DEFAULT, colour::TRANSPARENT),
            cursor: (0, 0),
            handle: (0, 0),
        };
        canvas.resize(width, height)?;
        Ok(canvas)
    }

    pub(crate) fn width(&self) -> i32 {
        self.width
    }

    pub(crate) fn height(&self) -> i32 {
        self.height
    }

    /// The cell at `(x, y)`, if it is on the canvas.
    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        Some(y * self.stride + x)
    }

    /// `caca_set_canvas_size` (`caca_resize`): the cells kept where both
    /// sizes cover them, new ones spaces in the current attribute, the
    /// cursor kept inside. A negative size is refused and changes nothing,
    /// as upstream's `EINVAL`, which its callers ignore. A row counts as at
    /// least one cell against [`MAX_CELLS`], so a canvas of width zero
    /// can't grow without bound either.
    ///
    /// Rows are stored with room to grow (`stride` at least the width,
    /// doubled when outgrown), so a canvas widened a column at a time, as
    /// the importer widens one, costs amortised linear time, where
    /// upstream's realloc-and-move is quadratic.
    pub(crate) fn resize(&mut self, width: i32, height: i32) -> Result<(), TooLarge> {
        let (Ok(w), Ok(h)) = (usize::try_from(width), usize::try_from(height)) else {
            return Ok(());
        };
        if !within_limit(w, h) {
            return Err(TooLarge);
        }
        let old_w = usize::try_from(self.width).unwrap_or(0);
        let old_h = usize::try_from(self.height).unwrap_or(0);
        if (w, h) == (old_w, old_h) {
            self.cursor = (self.cursor.0.min(width), self.cursor.1.min(height));
            return Ok(());
        }
        let blank = u32::from(b' ');
        if w > self.stride
            || self.stride > 4 * w.max(16)
            || self.stride.saturating_mul(h) > 2 * MAX_CELLS
        {
            // A new layout: wider than the room, or far narrower than it.
            let stride = if w > self.stride {
                w.max(2 * self.stride).min(MAX_CELLS)
            } else {
                w
            };
            let mut chars = vec![blank; stride * h];
            let mut attrs = vec![self.curattr; stride * h];
            let keep = w.min(old_w);
            for y in 0..h.min(old_h) {
                let (from, to) = (y * self.stride, y * stride);
                chars[to..to + keep].copy_from_slice(&self.chars[from..from + keep]);
                attrs[to..to + keep].copy_from_slice(&self.attrs[from..from + keep]);
            }
            self.chars = chars;
            self.attrs = attrs;
            self.stride = stride;
        } else {
            // In place: new columns of kept rows, and new rows, made blank
            // (a narrowing earlier may have left old cells there).
            self.chars.resize(self.stride * h, blank);
            self.attrs.resize(self.stride * h, self.curattr);
            let widened = if w > old_w { 0..h.min(old_h) } else { 0..0 };
            for y in widened {
                let row = y * self.stride;
                self.chars[row + old_w..row + w].fill(blank);
                self.attrs[row + old_w..row + w].fill(self.curattr);
            }
            for y in old_h..h {
                let row = y * self.stride;
                self.chars[row..row + w].fill(blank);
                self.attrs[row..row + w].fill(self.curattr);
            }
        }
        self.width = width;
        self.height = height;
        self.cursor = (self.cursor.0.min(width), self.cursor.1.min(height));
        Ok(())
    }

    /// The cells packed row after row (`stride` the width), as the
    /// transforms read them.
    fn compact(&mut self) {
        let w = usize::try_from(self.width).unwrap_or(0);
        let h = usize::try_from(self.height).unwrap_or(0);
        if self.stride != w {
            for y in 0..h {
                self.chars
                    .copy_within(y * self.stride..y * self.stride + w, y * w);
                self.attrs
                    .copy_within(y * self.stride..y * self.stride + w, y * w);
            }
            self.stride = w;
        }
        self.chars.truncate(w * h);
        self.attrs.truncate(w * h);
    }

    /// `caca_get_char`: a space off the canvas.
    pub(crate) fn get_char(&self, x: i32, y: i32) -> u32 {
        self.index(x, y).map_or(u32::from(b' '), |i| self.chars[i])
    }

    /// `caca_get_attr`: the current attribute off the canvas.
    pub(crate) fn get_attr(&self, x: i32, y: i32) -> u32 {
        self.index(x, y).map_or(self.curattr, |i| self.attrs[i])
    }

    pub(crate) fn curattr(&self) -> u32 {
        self.curattr
    }

    /// `caca_set_attr`: a value below 0x10 sets the style bits only.
    pub(crate) fn set_attr(&mut self, attr: u32) {
        self.curattr = if attr < 0x10 {
            (self.curattr & 0xffff_fff0) | attr
        } else {
            attr
        };
    }

    /// `caca_set_color_ansi`, for the colours libcaca knows (0 to 0x20).
    pub(crate) fn set_color_ansi(&mut self, fg: u8, bg: u8) {
        if fg > 0x20 || bg > 0x20 {
            return;
        }
        self.curattr = (self.curattr & 0x0000_000f) | ansi_attr(fg, bg);
    }

    /// `caca_set_canvas_handle`.
    pub(crate) fn set_handle(&mut self, x: i32, y: i32) {
        self.handle = (x, y);
    }

    /// `caca_put_char`, with upstream's fullwidth fix-ups.
    pub(crate) fn put_char(&mut self, x: i32, y: i32, ch: u32) {
        if ch == MAGIC_FULLWIDTH {
            return;
        }
        let mut ch = ch;
        let mut fullwidth = is_fullwidth(ch);
        if x >= self.width || y < 0 || y >= self.height {
            return;
        }
        let x = if x == -1 && fullwidth {
            ch = u32::from(b' ');
            fullwidth = false;
            0
        } else if x < 0 {
            return;
        } else {
            x
        };
        let Some(i) = self.index(x, y) else { return };
        let attr = self.curattr;
        if x > 0 && self.chars[i] == MAGIC_FULLWIDTH {
            self.chars[i - 1] = u32::from(b' ');
        }
        if fullwidth {
            if x + 1 == self.width {
                ch = u32::from(b' ');
            } else {
                if x + 2 < self.width && self.chars[i + 2] == MAGIC_FULLWIDTH {
                    self.chars[i + 2] = u32::from(b' ');
                }
                self.chars[i + 1] = MAGIC_FULLWIDTH;
                self.attrs[i + 1] = attr;
            }
        } else if x + 1 != self.width && self.chars[i + 1] == MAGIC_FULLWIDTH {
            self.chars[i + 1] = u32::from(b' ');
        }
        self.chars[i] = ch;
        self.attrs[i] = attr;
    }

    /// `caca_put_attr`: a value below 0x10 sets the style bits only; the
    /// other half of a fullwidth character takes it too.
    pub(crate) fn put_attr(&mut self, x: i32, y: i32, attr: u32) {
        let Some(i) = self.index(x, y) else { return };
        self.attrs[i] = if attr < 0x10 {
            (self.attrs[i] & 0xffff_fff0) | attr
        } else {
            attr
        };
        if x > 0 && self.chars[i] == MAGIC_FULLWIDTH {
            self.attrs[i - 1] = self.attrs[i];
        } else if x + 1 < self.width && self.chars[i + 1] == MAGIC_FULLWIDTH {
            self.attrs[i + 1] = self.attrs[i];
        }
    }

    /// `caca_blit(self, x, y, src, NULL)`, with upstream's fix-ups of
    /// split fullwidth characters (including its reading of the source's
    /// first row for the right edge).
    pub(crate) fn blit(&mut self, x: i32, y: i32, src: &Self) {
        let x = x - src.handle.0;
        let y = y - src.handle.1;
        let start_i = if x < 0 { -x } else { 0 };
        let start_j = if y < 0 { -y } else { 0 };
        let end_i = if x + src.width >= self.width {
            self.width - x
        } else {
            src.width
        };
        let end_j = if y + src.height >= self.height {
            self.height - y
        } else {
            src.height
        };
        if start_i > src.width || start_j > src.height || start_i >= end_i || start_j >= end_j {
            return;
        }
        let stride = end_i - start_i;
        let Ok(len) = usize::try_from(stride) else {
            return;
        };
        for j in start_j..end_j {
            let (Some(dst), Some(srci)) = (self.index(start_i + x, j + y), src.index(start_i, j))
            else {
                continue;
            };
            if start_i + x != 0 && self.chars[dst] == MAGIC_FULLWIDTH {
                self.chars[dst - 1] = u32::from(b' ');
            }
            if end_i + x < self.width && self.chars[dst + len] == MAGIC_FULLWIDTH {
                self.chars[dst + len] = u32::from(b' ');
            }
            self.chars[dst..dst + len].copy_from_slice(&src.chars[srci..srci + len]);
            self.attrs[dst..dst + len].copy_from_slice(&src.attrs[srci..srci + len]);
            if src.chars[srci] == MAGIC_FULLWIDTH {
                self.chars[dst] = u32::from(b' ');
            }
            if end_i < src.width && src.get_char(end_i, 0) == MAGIC_FULLWIDTH {
                self.chars[dst + len - 1] = u32::from(b' ');
            }
        }
    }

    /// `caca_set_canvas_boundaries`: a new canvas of `w` by `h` whose
    /// origin is this one's `(x, y)` (less its handle, as `caca_blit`
    /// takes it), the cells outside spaces. Upstream swaps in the new
    /// canvas's frame, so the current attribute, the cursor and the handle
    /// are a new canvas's too.
    pub(crate) fn set_boundaries(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> Result<(), TooLarge> {
        if w < 0 || h < 0 {
            return Ok(());
        }
        let mut new = Self::new(w, h)?;
        new.blit(-x, -y, self);
        *self = new;
        Ok(())
    }

    /// `caca_draw_line` from `(x1, y)` to `(x2, y)`: the cells in between,
    /// clipped to the canvas, drawn from `x1` towards `x2`.
    pub(crate) fn draw_hline(&mut self, x1: i32, x2: i32, y: i32, ch: u32) {
        if y < 0 || y >= self.height {
            return;
        }
        let (lo, hi) = (x1.min(x2).max(0), x1.max(x2).min(self.width - 1));
        if lo > hi {
            return;
        }
        if x1 <= x2 {
            for x in lo..=hi {
                self.put_char(x, y, ch);
            }
        } else {
            for x in (lo..=hi).rev() {
                self.put_char(x, y, ch);
            }
        }
    }

    /// `caca_fill_box`: the rectangle from `(x, y)`, `w` by `h`, clipped.
    pub(crate) fn fill_box(&mut self, x: i32, y: i32, w: i32, h: i32, ch: u32) {
        let (mut x1, mut x2) = (x, x + w - 1);
        let (mut y1, mut y2) = (y, y + h - 1);
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
        }
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
        }
        let (xmax, ymax) = (self.width - 1, self.height - 1);
        if x2 < 0 || y2 < 0 || x1 > xmax || y1 > ymax {
            return;
        }
        for j in y1.max(0)..=y2.min(ymax) {
            for i in x1.max(0)..=x2.min(xmax) {
                self.put_char(i, j, ch);
            }
        }
    }

    /// `caca_draw_cp437_box` (`box.c`'s `draw_box` with ─ │ ┌ └ ┐ ┘).
    pub(crate) fn draw_cp437_box(&mut self, x: i32, y: i32, w: i32, h: i32) {
        const CHARS: [u32; 6] = [0x2500, 0x2502, 0x250c, 0x2514, 0x2510, 0x2518];
        let (mut x1, mut x2) = (x, x + w - 1);
        let (mut y1, mut y2) = (y, y + h - 1);
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
        }
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
        }
        let (xmax, ymax) = (self.width - 1, self.height - 1);
        if x2 < 0 || y2 < 0 || x1 > xmax || y1 > ymax {
            return;
        }
        let from_x = if x1 < 0 { 1 } else { x1 + 1 };
        let from_y = if y1 < 0 { 1 } else { y1 + 1 };
        if y1 >= 0 {
            for i in (from_x..x2).take_while(|&i| i < xmax) {
                self.put_char(i, y1, CHARS[0]);
            }
        }
        if y2 <= ymax {
            for i in (from_x..x2).take_while(|&i| i < xmax) {
                self.put_char(i, y2, CHARS[0]);
            }
        }
        if x1 >= 0 {
            for j in (from_y..y2).take_while(|&j| j < ymax) {
                self.put_char(x1, j, CHARS[1]);
            }
        }
        if x2 <= xmax {
            for j in (from_y..y2).take_while(|&j| j < ymax) {
                self.put_char(x2, j, CHARS[1]);
            }
        }
        self.put_char(x1, y1, CHARS[2]);
        self.put_char(x1, y2, CHARS[3]);
        self.put_char(x2, y1, CHARS[4]);
        self.put_char(x2, y2, CHARS[5]);
    }

    /// One row's characters and attributes, for the exporters.
    pub(crate) fn row(&self, y: i32) -> (&[u32], &[u32]) {
        let w = usize::try_from(self.width).unwrap_or(0);
        let (Ok(y), true) = (usize::try_from(y), y < self.height) else {
            return (&[], &[]);
        };
        let range = y * self.stride..y * self.stride + w;
        match (self.chars.get(range.clone()), self.attrs.get(range)) {
            (Some(c), Some(a)) => (c, a),
            _ => (&[], &[]),
        }
    }

    /// The cells, for the transforms.
    pub(crate) fn cells_mut(&mut self) -> (&mut [u32], &mut [u32]) {
        self.compact();
        (&mut self.chars, &mut self.attrs)
    }

    /// Replaces the cells with `chars` and `attrs` of `width` by `height`
    /// (the rotations' new canvases); the cursor and handle as given.
    pub(crate) fn replace(
        &mut self,
        width: i32,
        height: i32,
        chars: Vec<u32>,
        attrs: Vec<u32>,
        cursor: (i32, i32),
        handle: (i32, i32),
    ) {
        self.width = width;
        self.height = height;
        self.stride = usize::try_from(width).unwrap_or(0);
        self.chars = chars;
        self.attrs = attrs;
        self.cursor = cursor;
        self.handle = handle;
    }

    pub(crate) fn handle(&self) -> (i32, i32) {
        self.handle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(canvas: &Canvas) -> String {
        (0..canvas.height())
            .map(|y| {
                (0..canvas.width())
                    .map(|x| char::from_u32(canvas.get_char(x, y)).unwrap_or('#'))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn resize_keeps_cells_and_fills_spaces() {
        let mut cv = Canvas::new(2, 1).unwrap();
        cv.put_char(0, 0, u32::from('a'));
        cv.put_char(1, 0, u32::from('b'));
        cv.resize(3, 2).unwrap();
        assert_eq!(text(&cv), "ab |   ");
        cv.resize(1, 2).unwrap();
        assert_eq!(text(&cv), "a| ");
        cv.resize(-1, 4).unwrap();
        assert_eq!((cv.width(), cv.height()), (1, 2));
        assert_eq!(cv.resize(4_194_305, 1), Err(TooLarge));
        assert_eq!(cv.resize(i32::MAX, i32::MAX), Err(TooLarge));
    }

    #[test]
    fn fullwidth_characters_take_two_cells() {
        let mut cv = Canvas::new(4, 1).unwrap();
        cv.put_char(1, 0, 0x65e5);
        assert_eq!(cv.get_char(2, 0), MAGIC_FULLWIDTH);
        // Overwriting the right half blanks the left one.
        cv.put_char(2, 0, u32::from('x'));
        assert_eq!(text(&cv), "  x ");
        // A fullwidth character in the last column is a space.
        cv.put_char(3, 0, 0x65e5);
        assert_eq!(cv.get_char(3, 0), u32::from(' '));
    }

    #[test]
    fn blit_copies_inside_the_destination() {
        let mut src = Canvas::new(3, 1).unwrap();
        for (x, c) in (0..).zip("abc".chars()) {
            src.put_char(x, 0, u32::from(c));
        }
        let mut dst = Canvas::new(4, 2).unwrap();
        dst.blit(2, 1, &src);
        assert_eq!(text(&dst), "    |  ab");
        src.set_handle(1, 0);
        let mut other = Canvas::new(2, 1).unwrap();
        other.blit(0, 0, &src);
        assert_eq!(text(&other), "bc");
    }

    #[test]
    fn the_cp437_box_frames_the_canvas() {
        let mut cv = Canvas::new(4, 3).unwrap();
        cv.draw_cp437_box(0, 0, 4, 3);
        assert_eq!(text(&cv), "┌──┐|│  │|└──┘");
    }

    #[test]
    fn nearest_ansi_reads_the_16_colours() {
        let attr = ansi_attr(colour::YELLOW, colour::TRANSPARENT);
        assert_eq!(attr_fg(attr), colour::YELLOW);
        assert_eq!(attr_bg(attr), colour::TRANSPARENT);
        assert_eq!(nearest_ansi(0x3fff), 15);
        assert_eq!(nearest_ansi(0x0100), colour::TRANSPARENT);
    }
}
