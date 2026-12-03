//! `FIGfont`s as libcaca 0.99.beta20's `caca/figfont.c` reads and draws
//! them (Copyright Sam Hocevar, WTFPL-2): the header, the glyphs and their
//! code tags, the end marks taken off, and the rendering with libcaca's
//! six horizontal smushing rules, wrapping by glyph at the width. The
//! font's print direction is read and ignored, as upstream ignores it.
//!
//! Upstream imports the whole font onto one canvas at load. sb builds a
//! glyph's rows when it is first drawn, for a font whose rows the importer
//! fills one by one ([`OnDemand`]), and imports the others whole.

use std::collections::HashMap;

use super::charset::{is_fullwidth, utf8_to_utf32};
use super::file::Lines;
use super::{Canvas, MAX_CELLS, TooLarge, import, within_limit};

/// The 95 standard glyphs (32 to 126), then the 7 German ones.
const STD_GLYPHS: usize = 127 - 32;
const EXT_GLYPHS: usize = STD_GLYPHS + 7;
const GERMAN: [u32; 7] = [196, 214, 220, 228, 246, 252, 223];

/// The tallest font sb reads (toilet spec, "Limits"); Ubuntu's tallest has
/// 19 rows.
pub(crate) const MAX_HEIGHT: i32 = 256;
/// The widest glyph line sb reads: the header's line length, which counts
/// the end marks (cells past it are never read).
pub(crate) const MAX_LENGTH: i32 = 1024 + 2;
/// The most glyph slots a font may hold (toilet spec, "Limits"): far
/// above Ubuntu's largest font, and a bound on a font of blank lines.
pub(crate) const MAX_GLYPHS: usize = 65_536 + EXT_GLYPHS;

/// libcaca's horizontal modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HMode {
    Default,
    Kern,
    Smush,
    None,
    Overlap,
}

impl HMode {
    /// `caca_set_figfont_smush`'s names; any other is the default.
    pub(crate) fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "kern" => Self::Kern,
            "smush" => Self::Smush,
            "none" => Self::None,
            "overlap" => Self::Overlap,
            _ => Self::Default,
        }
    }
}

/// A loaded font and its rendering state (`struct caca_charfont`).
#[derive(Debug)]
pub(crate) struct FigFont {
    term_width: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    hmode: HMode,
    hsmushrule: u32,
    height: i32,
    max_length: i32,
    old_layout: i32,
    full_layout: i32,
    /// Each glyph's code and width, in the file's order.
    lookup: Vec<(u32, i32)>,
    /// Each code's first slot, as upstream's linear search finds it.
    first: HashMap<u32, usize>,
    glyphs: Glyphs,
    charcv: Canvas,
}

/// Where the glyphs' cells come from.
#[derive(Debug)]
enum Glyphs {
    /// The whole font canvas, imported and its end marks taken off, as
    /// `open_charfont` builds it at load.
    Whole(Canvas),
    /// A plain font's rows, each glyph's built when it is first drawn.
    OnDemand(Box<OnDemand>),
}

/// What taking the end marks off a row reads from the header.
#[derive(Debug, Clone, Copy)]
struct Marks {
    hardblank: u32,
    max_length: i32,
    height: i32,
}

/// A font whose glyph rows hold no byte the importer acts on but the line
/// feed (no CR, TAB, BS, FF or ESC). The importer then fills the font
/// canvas row by row, each row from the bytes between two line feeds and
/// each cell once, and taking the end marks off a row reads and writes
/// that row alone. So a glyph's rows, and the canvas's first row, which
/// `blit` reads for the right edge, are built on their own when the glyph
/// is first drawn, with the cells and the width the whole canvas gives
/// them.
#[derive(Debug)]
struct OnDemand {
    data: Vec<u8>,
    /// Where each canvas row starts in `data` (a font inflates to at most
    /// 8 MiB).
    rows: Vec<u32>,
    /// The whole canvas's size.
    width: i32,
    height: i32,
    marks: Marks,
    /// Each glyph built, by slot: the canvas's first row unless the glyph
    /// starts there, then the glyph's rows, the handle on the first of
    /// them.
    built: HashMap<usize, Canvas>,
    /// The cells `built` holds, kept within the whole canvas's (`fits`).
    cells: usize,
}

/// A glyph's code and its width.
type Glyph = (u32, i32);

/// Why a font didn't load, for the run log.
pub(crate) type LoadError = String;

/// sscanf's `%u` and `%i` on the header: white space, an optional sign,
/// digits in the base (`%i`'s `0x` and `0` prefixes), the value wrapped
/// to 32 bits as C stores it. `None` when no digit was read.
fn scan_number(s: &[u8], pos: &mut usize, auto_base: bool) -> Option<i32> {
    while s.get(*pos).is_some_and(|&c| crate::c_isspace(c)) {
        *pos += 1;
    }
    let neg = match s.get(*pos) {
        Some(b'-') => {
            *pos += 1;
            true
        }
        Some(b'+') => {
            *pos += 1;
            false
        }
        _ => false,
    };
    let mut base = 10;
    if auto_base && s.get(*pos) == Some(&b'0') {
        if matches!(s.get(*pos + 1), Some(b'x' | b'X'))
            && s.get(*pos + 2).is_some_and(u8::is_ascii_hexdigit)
        {
            base = 16;
            *pos += 2;
        } else {
            base = 8;
        }
    }
    let start = *pos;
    let mut value: u64 = 0;
    while let Some(d) = s.get(*pos).and_then(|&c| char::from(c).to_digit(base)) {
        value = value
            .saturating_mul(u64::from(base))
            .saturating_add(u64::from(d));
        *pos += 1;
    }
    if *pos == start {
        return None;
    }
    let low = i32::from_le_bytes(value.to_le_bytes()[..4].try_into().ok()?);
    Some(if neg { low.wrapping_neg() } else { low })
}

/// A code tag's `%x` or `%u`, stored in an `unsigned int`.
fn scan_code(line: &[u8]) -> u32 {
    let hex = line.get(1) == Some(&b'x');
    let digits = if hex { &line[2..] } else { line };
    let base = if hex { 16 } else { 10 };
    let mut value: u64 = 0;
    for &c in digits {
        let Some(d) = char::from(c).to_digit(base) else {
            break;
        };
        value = value
            .saturating_mul(u64::from(base))
            .saturating_add(u64::from(d));
    }
    u32::from_le_bytes(value.to_le_bytes()[..4].try_into().unwrap_or([0; 4]))
}

impl FigFont {
    /// `open_charfont` after the file opened, then `caca_canvas_set_figfont`'s
    /// and toilet's settings: `hmode` and the width.
    pub(crate) fn load(
        mut f: Lines,
        hmode: HMode,
        term_width: i32,
    ) -> Result<Result<Self, LoadError>, TooLarge> {
        let header = match Header::parse(f.gets().unwrap_or_default()) {
            Ok(header) => header,
            Err(why) => return Ok(Err(why)),
        };
        // Comment lines: a count past the file's end reads nothing more.
        for _ in 0..header.comment_lines {
            if f.gets().is_none() {
                break;
            }
        }
        let (mut lookup, data) = match read_glyphs(&mut f, header.height) {
            Ok(read) => read,
            Err(why) => return Ok(Err(why)),
        };
        let marks = Marks {
            hardblank: header.hardblank,
            max_length: header.max_length,
            height: header.height,
        };
        let glyphs = match OnDemand::scan(data, marks)? {
            Ok(plain) => Glyphs::OnDemand(Box::new(plain)),
            Err(data) => {
                let mut fontcv = Canvas::new(0, 0)?;
                import::utf8(&mut fontcv, &data)?;
                strip_end_marks(&mut fontcv, &mut lookup, marks)?;
                Glyphs::Whole(fontcv)
            }
        };
        let mut first = HashMap::with_capacity(lookup.len());
        for (slot, &(code, _)) in lookup.iter().enumerate() {
            first.entry(code).or_insert(slot);
        }
        let mut font = Self {
            term_width: 80,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            hmode: HMode::Default,
            hsmushrule: 0,
            height: header.height,
            max_length: header.max_length,
            old_layout: header.old_layout,
            full_layout: header.full_layout,
            lookup,
            first,
            glyphs,
            charcv: Canvas::new(0, 0)?,
        };
        // caca_canvas_set_figfont, then toilet's caca_set_figfont_smush
        // and caca_set_figfont_width, each updating the settings: the
        // first, in the default mode, may set the smush rule the others
        // keep.
        font.update_settings()?;
        font.hmode = hmode;
        font.update_settings()?;
        font.term_width = term_width;
        font.update_settings()?;
        Ok(Ok(font))
    }

    /// `update_figfont_settings`.
    fn update_settings(&mut self) -> Result<(), TooLarge> {
        let (old, full) = (self.old_layout, self.full_layout);
        if full & 0x3f != 0 {
            self.hsmushrule = u32::try_from(full & 0x3f).unwrap_or(0);
        } else if old > 0 {
            self.hsmushrule = u32::try_from(old).unwrap_or(0);
        }
        if self.hmode == HMode::Default {
            self.hmode = if old == -1 {
                HMode::None
            } else if old == 0 && (full & 0xc0) == 0x40 {
                HMode::Kern
            } else if (old & 0x3f) != 0 && (full & 0x3f) != 0 && (full & 0x80) != 0 {
                self.hsmushrule = u32::try_from(full & 0x3f).unwrap_or(0);
                HMode::Smush
            } else if old == 0 && (full & 0xbf) == 0x80 {
                self.hsmushrule = 0x3f;
                HMode::Smush
            } else {
                HMode::Overlap
            };
        }
        // The header's line length counts the two end marks.
        self.charcv = Canvas::new(self.max_length - 2, self.height)?;
        Ok(())
    }

    /// `caca_put_figchar`: the glyph of `ch` at the cursor, smushed into
    /// what is there per the mode, after a wrap at the width.
    pub(crate) fn put(&mut self, cv: &mut Canvas, ch: u32) -> Result<(), TooLarge> {
        match ch {
            0x0d => return Ok(()),
            0x0a => {
                self.x = 0;
                self.y += self.height;
                return Ok(());
            }
            _ => {}
        }
        let Some(&c) = self.first.get(&ch).filter(|_| ch != 0) else {
            return Ok(());
        };
        let h = self.height;
        let top = i32::try_from(c).map_err(|_| TooLarge)? * h;
        // Once the glyphs built would hold more cells than the whole
        // canvas, the font is imported whole and drawn from that, so a
        // title of nearly every glyph costs at most twice the import.
        if let Glyphs::OnDemand(plain) = &mut self.glyphs
            && !plain.fits(c, top)
        {
            // The glyphs built and the rows go before the whole canvas is
            // made.
            plain.built = HashMap::new();
            plain.rows = Vec::new();
            let fontcv = plain.whole(&mut self.lookup)?;
            self.glyphs = Glyphs::Whole(fontcv);
        }
        // The canvas the glyph is read from, and the glyph's first row on
        // it: `top` on the whole canvas, the handle on a glyph's own.
        let (fontcv, top) = match &mut self.glyphs {
            Glyphs::Whole(fontcv) => {
                fontcv.set_handle(0, top);
                (&*fontcv, top)
            }
            Glyphs::OnDemand(plain) => {
                let glyph = plain.glyph(c, top, &mut self.lookup)?;
                (glyph, glyph.handle().1)
            }
        };
        let w = self.lookup[c].1;
        self.charcv.blit(0, 0, fontcv);

        if self.x != 0 && self.x + w > self.term_width {
            self.x = 0;
            self.y += h;
        }
        let overlap = match self.hmode {
            HMode::Smush | HMode::Kern | HMode::Overlap => {
                let extra = self.hmode == HMode::Overlap;
                let mut overlap = w;
                for y in 0..h {
                    let mut xright = 0;
                    while xright < overlap && self.charcv.get_char(xright, y) == u32::from(b' ') {
                        xright += 1;
                    }
                    let mut xleft = 0;
                    while xright + xleft < overlap
                        && xleft < self.x
                        && cv.get_char(self.x - 1 - xleft, self.y + y) == u32::from(b' ')
                    {
                        xleft += 1;
                    }
                    if extra && xleft < self.x {
                        xleft += 1;
                    }
                    if self.hmode == HMode::Smush
                        && xleft < self.x
                        && hsmush(
                            cv.get_char(self.x - 1 - xleft, self.y + y),
                            self.charcv.get_char(xright, y),
                            self.hsmushrule,
                        ) != 0
                    {
                        xleft += 1;
                    }
                    overlap = overlap.min(xleft + xright);
                }
                overlap
            }
            HMode::None => 0,
            // Never left after `update_settings`; upstream returns -1.
            HMode::Default => return Ok(()),
        };

        if self.x + w - overlap > self.w {
            self.w = (self.x + w - overlap).min(self.term_width);
        }
        if self.y + h > self.h {
            self.h = self.y + h;
        }
        cv.resize(self.w, self.h)?;
        for y in 0..h {
            for x in 0..w {
                let tmpat = fontcv.get_attr(x, y + top);
                let ch2 = self.charcv.get_char(x, y);
                if ch2 == u32::from(b' ') {
                    continue;
                }
                let (cx, cy) = (self.x + x - overlap, self.y + y);
                let ch1 = cv.get_char(cx, cy);
                if ch1 == u32::from(b' ') || self.hmode != HMode::Smush {
                    cv.put_char(cx, cy, ch2);
                } else {
                    cv.put_char(cx, cy, hsmush(ch1, ch2, self.hsmushrule));
                }
                // Upstream puts the attribute without the overlap.
                cv.put_attr(self.x + x, self.y + y, tmpat);
            }
        }
        self.x += w - overlap;
        Ok(())
    }

    /// `caca_flush_figlet`: the canvas cut to what was drawn, hardblanks
    /// back to spaces, the cursor reset.
    pub(crate) fn flush(&mut self, cv: &mut Canvas) -> Result<(), TooLarge> {
        cv.resize(self.w, self.h)?;
        for y in 0..self.h {
            for x in 0..self.w {
                if cv.get_char(x, y) == 0xa0 {
                    let attr = cv.get_attr(x, y);
                    cv.put_char(x, y, u32::from(b' '));
                    cv.put_attr(x, y, attr);
                }
            }
        }
        self.x = 0;
        self.y = 0;
        self.w = 0;
        self.h = 0;
        Ok(())
    }
}

/// A `FIGfont`'s header line.
#[derive(Debug)]
struct Header {
    hardblank: u32,
    height: i32,
    max_length: i32,
    old_layout: i32,
    full_layout: i32,
    comment_lines: u32,
}

impl Header {
    /// `sscanf(buf, "%*[ft]lf2a%6s %u %u %u %i %u %u %u %u", ...)`, at
    /// least six conversions, then upstream's layout checks and sb's
    /// limits.
    fn parse(line: &[u8]) -> Result<Self, LoadError> {
        let mut p = line.iter().take_while(|&&c| c == b'f' || c == b't').count();
        if p == 0 || !line[p..].starts_with(b"lf2a") {
            return Err("invalid header".into());
        }
        p += 4;
        while line.get(p).is_some_and(|&c| crate::c_isspace(c)) {
            p += 1;
        }
        let hb_start = p;
        while p < line.len() && p - hb_start < 6 && !crate::c_isspace(line[p]) {
            p += 1;
        }
        if p == hb_start {
            return Err("invalid header".into());
        }
        let mut hardblank = line[hb_start..p].to_vec();
        hardblank.push(0);
        let mut fields = [0i32; 8];
        let mut count = 1;
        for (k, field) in fields.iter_mut().enumerate() {
            let Some(v) = scan_number(line, &mut p, k == 3) else {
                break;
            };
            *field = v;
            count += 1;
        }
        if count < 6 {
            return Err("invalid header".into());
        }
        let [
            height,
            _baseline,
            max_length,
            old_layout,
            comment_lines,
            _dir,
            full_layout,
            _tags,
        ] = fields;
        let full_layout = if count > 7 { full_layout } else { 0 };
        if !(-1..=63).contains(&old_layout)
            || full_layout > 32767
            || ((full_layout & 0x80) != 0 && full_layout.trailing_zeros() >= 6 && old_layout != 0)
        {
            return Err("invalid layout".into());
        }
        if !(0..=MAX_HEIGHT).contains(&height) || !(2..=MAX_LENGTH).contains(&max_length) {
            return Err(format!(
                "height {height} or line length {max_length} outside sb's limits"
            ));
        }
        Ok(Self {
            hardblank: utf8_to_utf32(&hardblank).0,
            height,
            max_length,
            old_layout,
            full_layout,
            // `%u` into an `unsigned int`.
            comment_lines: u32::from_le_bytes(comment_lines.to_le_bytes()),
        })
    }
}

/// The glyphs' codes and their rows' bytes, as `open_charfont`'s loop
/// reads them until the file's end.
fn read_glyphs(f: &mut Lines, height: i32) -> Result<(Vec<Glyph>, Vec<u8>), LoadError> {
    let mut lookup: Vec<Glyph> = Vec::new();
    let mut data: Vec<u8> = Vec::new();
    while !f.eof() {
        let glyph = lookup.len();
        if glyph >= MAX_GLYPHS {
            return Err(format!("more than {MAX_GLYPHS} glyphs"));
        }
        let code = if glyph < STD_GLYPHS {
            u32::try_from(32 + glyph).unwrap_or(0)
        } else if glyph < EXT_GLYPHS {
            GERMAN[glyph - STD_GLYPHS]
        } else {
            let Some(line) = f.gets() else { break };
            // Upstream's `continue` runs the loop's `glyphs++`: the slot
            // is counted with no code set and no rows read, so later
            // glyphs' rows sit one glyph further down the font canvas
            // than their data. The slot's code is read as 0, which no
            // input character is.
            match line.first() {
                // Blank lines are ignored, as in jacky.flf.
                Some(b'\n' | b'\r') => {
                    lookup.push((0, 0));
                    continue;
                }
                // Negative codes are skipped with their glyph, as in
                // ivrit.flf.
                Some(b'-') => {
                    for _ in 0..height {
                        f.gets();
                    }
                    lookup.push((0, 0));
                    continue;
                }
                Some(c) if c.is_ascii_digit() => scan_code(line),
                _ => return Err(format!("glyph #{glyph} has no valid code")),
            }
        };
        lookup.push((code, 0));
        for _ in 0..height {
            if let Some(line) = f.gets() {
                data.extend_from_slice(line);
            }
        }
    }
    if lookup.len() < EXT_GLYPHS {
        return Err(format!(
            "only {} glyphs, expected at least {EXT_GLYPHS}",
            lookup.len()
        ));
    }
    Ok((lookup, data))
}

/// The end marks taken off each row of the whole canvas ([`strip_row`]).
fn strip_end_marks(
    fontcv: &mut Canvas,
    lookup: &mut [Glyph],
    marks: Marks,
) -> Result<(), TooLarge> {
    let rows = i32::try_from(lookup.len())
        .ok()
        .and_then(|n| n.checked_mul(marks.height))
        .ok_or(TooLarge)?;
    // Rows past the canvas read as spaces and change nothing.
    for j in 0..rows.min(fontcv.height()) {
        strip_row(fontcv, j, j, lookup, marks);
    }
    Ok(())
}

/// The end marks taken off canvas row `j`, held in `cv`'s row `row`,
/// scanning from the header's line length leftwards (cells past the
/// canvas read as spaces), its glyph's width set when this is the glyph's
/// first row with a mark, and hardblanks as U+00A0 until the flush. No
/// other row is read or written.
fn strip_row(cv: &mut Canvas, row: i32, j: i32, lookup: &mut [Glyph], marks: Marks) {
    let mut oldch = 0;
    for i in (0..marks.max_length.min(cv.width())).rev() {
        let mut ch = cv.get_char(i, row);
        if ch == marks.hardblank {
            ch = 0xa0;
            cv.put_char(i, row, ch);
        }
        if oldch != 0 && ch != oldch {
            let entry = usize::try_from(j / marks.height)
                .ok()
                .and_then(|g| lookup.get_mut(g));
            if let Some(entry) = entry.filter(|e| e.1 == 0) {
                entry.1 = i + 1;
            }
        } else if oldch != 0 && ch == oldch {
            cv.put_char(i, row, u32::from(b' '));
        } else if ch != u32::from(b' ') {
            oldch = ch;
            cv.put_char(i, row, u32::from(b' '));
        }
    }
}

impl OnDemand {
    /// The canvas rows of `data` and the canvas's size, stepping through
    /// it as `import::utf8` does on a canvas that grows (a line feed ends a
    /// row and starts the next, a character takes one or two cells), or
    /// `data` back when it holds a byte the importer acts on. Past sb's
    /// limit, the error the import gives.
    fn scan(data: Vec<u8>, marks: Marks) -> Result<Result<Self, Vec<u8>>, TooLarge> {
        if data
            .iter()
            .any(|b| matches!(b, b'\r' | b'\t' | 0x08 | 0x0c | 0x1b))
        {
            return Ok(Err(data));
        }
        let mut rows = vec![0];
        let (mut x, mut width) = (0usize, 0usize);
        let mut pos = 0;
        while pos < data.len() {
            let byte = data[pos];
            if byte == b'\n' {
                pos += 1;
                // Past sb's limit in rows alone, the import fails as the
                // size check below does: the scan stops here.
                if rows.len() >= MAX_CELLS {
                    return Err(TooLarge);
                }
                rows.push(u32::try_from(pos).map_err(|_| TooLarge)?);
                x = 0;
                continue;
            }
            if byte.is_ascii() {
                // One byte, one cell: what the decoder gives for it.
                x += 1;
                width = width.max(x);
                pos += 1;
                continue;
            }
            let (decoded, bytes) = utf8_to_utf32(&data[pos..data.len().min(pos + 6)]);
            // A byte that starts no character is read as itself.
            let ch = if bytes == 0 { u32::from(byte) } else { decoded };
            x += if is_fullwidth(ch) { 2 } else { 1 };
            width = width.max(x);
            pos += bytes.max(1);
        }
        // The importer's canvas takes a row at the first character and at
        // each line feed.
        let height = if data.is_empty() { 0 } else { rows.len() };
        if !within_limit(width, height) {
            return Err(TooLarge);
        }
        Ok(Ok(Self {
            data,
            rows,
            width: i32::try_from(width).map_err(|_| TooLarge)?,
            height: i32::try_from(height).map_err(|_| TooLarge)?,
            marks,
            built: HashMap::new(),
            cells: 0,
        }))
    }

    /// The rows the canvas of a glyph whose rows start at `top` holds:
    /// the canvas's first row unless the glyph starts there, and the
    /// glyph's rows on the canvas.
    fn rows_for(&self, top: i32) -> (i32, i32) {
        (
            i32::from(top > 0),
            (self.height - top).clamp(0, self.marks.height),
        )
    }

    /// The cells of `rows` rows of the canvas, a row counting as at least
    /// one, as against [`MAX_CELLS`].
    fn cells_of(&self, rows: i32) -> usize {
        let width = usize::try_from(self.width.max(1)).unwrap_or(MAX_CELLS);
        width * usize::try_from(rows).unwrap_or(0)
    }

    /// The cells the canvas of a glyph whose rows start at `top` holds.
    fn glyph_cells(&self, top: i32) -> usize {
        let (first, own) = self.rows_for(top);
        self.cells_of(first + own)
    }

    /// Whether the glyph in `slot` (rows from `top`) is built, or fits
    /// with the glyphs built within the whole canvas's cells.
    fn fits(&self, slot: usize, top: i32) -> bool {
        self.built.contains_key(&slot)
            || self.cells + self.glyph_cells(top) <= self.cells_of(self.height)
    }

    /// The whole font canvas, as [`FigFont::load`] imports a font that
    /// isn't plain, the widths not set yet read from it.
    fn whole(&self, lookup: &mut [Glyph]) -> Result<Canvas, TooLarge> {
        let mut fontcv = Canvas::new(0, 0)?;
        import::utf8(&mut fontcv, &self.data)?;
        strip_end_marks(&mut fontcv, lookup, self.marks)?;
        Ok(fontcv)
    }

    /// The glyph in `slot`, whose rows start at `top`, built the first
    /// time (once [`OnDemand::fits`] said it may be), its width set from
    /// its rows as the whole canvas sets it.
    fn glyph(&mut self, slot: usize, top: i32, lookup: &mut [Glyph]) -> Result<&Canvas, TooLarge> {
        if !self.built.contains_key(&slot) {
            let (first, own) = self.rows_for(top);
            // Within the whole canvas's cells (`fits`), so within sb's limit.
            let mut cv = Canvas::new(self.width, first + own)?;
            if first == 1 {
                self.build_row(&mut cv, 0, 0, lookup)?;
            }
            for k in 0..own {
                self.build_row(&mut cv, first + k, top + k, lookup)?;
            }
            cv.set_handle(0, first);
            self.cells += self.glyph_cells(top);
            self.built.insert(slot, cv);
        }
        Ok(&self.built[&slot])
    }

    /// Canvas row `j` imported onto `cv`'s row `row`, its end marks taken
    /// off: a glyph's canvas holds the first row and rows of its slot,
    /// below `lookup.len()` glyphs' rows, which the whole canvas takes the
    /// end marks off too.
    fn build_row(
        &self,
        cv: &mut Canvas,
        row: i32,
        j: i32,
        lookup: &mut [Glyph],
    ) -> Result<(), TooLarge> {
        let offset = |k: usize| self.rows.get(k).map(|&r| r as usize);
        let at = usize::try_from(j).unwrap_or(usize::MAX);
        let start = offset(at).unwrap_or(self.data.len());
        // A row ends before its line feed; the last at the data's end.
        let end = offset(at.saturating_add(1)).map_or(self.data.len(), |next| next - 1);
        cv.cursor = (0, row);
        import::utf8(cv, &self.data[start..end])?;
        strip_row(cv, row, j, lookup, self.marks);
        Ok(())
    }
}

/// `hsmush`: the character two smush into, or 0 when the rules don't
/// allow it.
fn hsmush(ch1: u32, ch2: u32, rule: u32) -> u32 {
    const CHARLIST: &[u8] = b"|/\\[]{}()<>";
    if (rule & 0x01) != 0 && ch1 == ch2 && ch1 != 0xa0 {
        return ch2;
    }
    if ch1 < 0x80 && ch2 < 0x80 {
        let class = |ch: u32| {
            CHARLIST
                .iter()
                .position(|&c| u32::from(c) == ch && ch != 0)
                .map(|i| i.div_ceil(2))
        };
        if rule & 0x02 != 0 {
            if ch1 == u32::from(b'_') && class(ch2).is_some() {
                return ch2;
            }
            if ch2 == u32::from(b'_') && class(ch1).is_some() {
                return ch1;
            }
        }
        if rule & 0x04 != 0
            && let (Some(left), Some(right)) = (class(ch1), class(ch2))
        {
            if left < right {
                return ch2;
            }
            if left > right {
                return ch1;
            }
        }
        if rule & 0x08 != 0 {
            // uint16_t sum and product, as upstream.
            let s = (ch1 + ch2) & 0xffff;
            let p = (ch1 * ch2) & 0xffff;
            if p == 15375 || p == 8463 || (p == 1640 && s == 81) {
                return u32::from(b'|');
            }
        }
        if rule & 0x10 != 0 {
            match (ch1 << 8) | ch2 {
                0x2f5c => return u32::from(b'|'),
                0x5c2f => return u32::from(b'Y'),
                0x3e3c => return u32::from(b'X'),
                _ => {}
            }
        }
        if (rule & 0x20) != 0 && ch1 == ch2 && ch1 == 0xa0 {
            return 0xa0;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::super::file::decode;
    use super::*;

    #[test]
    fn header_numbers_scan_as_sscanf_does() {
        let mut p = 0;
        assert_eq!(scan_number(b" 12 x", &mut p, false), Some(12));
        let mut p = 0;
        assert_eq!(scan_number(b"-1", &mut p, true), Some(-1));
        let mut p = 0;
        assert_eq!(scan_number(b"0x1f", &mut p, true), Some(31));
        let mut p = 0;
        assert_eq!(scan_number(b"017", &mut p, true), Some(15));
        let mut p = 0;
        assert_eq!(scan_number(b"x", &mut p, false), None);
        assert_eq!(scan_code(b"0x41\n"), 0x41);
        assert_eq!(scan_code(b"0123 x"), 123);
    }

    #[test]
    fn smush_rules() {
        let c = |ch: char| u32::from(ch);
        assert_eq!(hsmush(c('|'), c('|'), 0x01), c('|'));
        assert_eq!(hsmush(c('_'), c('/'), 0x02), c('/'));
        assert_eq!(hsmush(c('['), c('{'), 0x04), c('{'));
        assert_eq!(hsmush(c('['), c(']'), 0x08), c('|'));
        assert_eq!(hsmush(c('('), c(')'), 0x08), c('|'));
        assert_eq!(hsmush(c('/'), c('\\'), 0x10), c('|'));
        assert_eq!(hsmush(c('\\'), c('/'), 0x10), c('Y'));
        assert_eq!(hsmush(c('>'), c('<'), 0x10), c('X'));
        // Rule 6 sits inside upstream's ASCII-only block, so it never
        // fires for U+00A0.
        assert_eq!(hsmush(0xa0, 0xa0, 0x20), 0);
        assert_eq!(hsmush(c('a'), c('b'), 0x3f), 0);
    }

    /// A two-row font with the 102 required glyphs, `#` the end mark, `$`
    /// the hardblank, and a code-tagged glyph for U+263A.
    fn font(layout: &str) -> Vec<u8> {
        let mut text = format!("flf2a$ 2 1 4 {layout} 1\ncomment\n");
        for i in 0..102 {
            let g = if i == 33 { "AA" } else { "$x" };
            let _ = write!(text, "{g}#\n{g}##\n");
        }
        text.push_str("9786\nOO#\nOO##\n");
        text.into_bytes()
    }

    fn load(text: &[u8]) -> FigFont {
        FigFont::load(decode(text).unwrap(), HMode::Default, 80)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_font_loads_its_glyphs_and_widths() {
        let mut f = FigFont::load(decode(&font("-1")).unwrap(), HMode::Default, 80)
            .unwrap()
            .unwrap();
        // A plain font's widths are read when its glyphs are first drawn.
        let mut cv = Canvas::new(0, 0).unwrap();
        for ch in ['A', '\u{263a}'] {
            f.put(&mut cv, u32::from(ch)).unwrap();
        }
        assert_eq!(f.lookup.len(), 103);
        assert_eq!(f.lookup[33], (u32::from('A'), 2));
        assert_eq!(f.lookup[102], (0x263a, 2));
        assert_eq!(f.hmode, HMode::None);
    }

    #[test]
    fn glyphs_render_side_by_side_and_wrap() {
        let mut f = FigFont::load(decode(&font("-1")).unwrap(), HMode::Default, 4)
            .unwrap()
            .unwrap();
        let mut cv = Canvas::new(0, 0).unwrap();
        for ch in "AAA".chars() {
            f.put(&mut cv, u32::from(ch)).unwrap();
        }
        f.flush(&mut cv).unwrap();
        assert_eq!((cv.width(), cv.height()), (4, 4));
        assert_eq!(cv.get_char(4, 0), u32::from(' '));
        assert_eq!(cv.get_char(0, 2), u32::from('A'));
    }

    /// A font with old layout 0 and full layout 128: the first settings
    /// update, in the default mode, sets smush rule 0x3f, which `-S` keeps
    /// (`caca_canvas_set_figfont`'s order), so `-S` smushes as the default.
    #[test]
    fn smush_mode_keeps_the_rule_the_default_set() {
        let mut text = "flf2a$ 1 1 4 0 0 0 128\n".to_owned();
        for i in 0..102 {
            text.push_str(if i == 40 || i == 76 { "|@@\n" } else { " @@\n" });
        }
        let draw = |mode| {
            let mut f = FigFont::load(decode(text.as_bytes()).unwrap(), mode, 80)
                .unwrap()
                .unwrap();
            let mut cv = Canvas::new(0, 0).unwrap();
            for ch in "Hl".chars() {
                f.put(&mut cv, u32::from(ch)).unwrap();
            }
            f.flush(&mut cv).unwrap();
            cv.width()
        };
        assert_eq!(draw(HMode::Default), 1);
        assert_eq!(draw(HMode::Smush), 1);
    }

    /// The font canvas imported whole and its end marks taken off, as
    /// upstream builds it, setting the widths in `lookup`; `None` past
    /// sb's limit.
    fn whole_canvas(data: &[u8], lookup: &mut [Glyph], marks: Marks) -> Option<Canvas> {
        let mut full = Canvas::new(0, 0).unwrap();
        import::utf8(&mut full, data).ok()?;
        strip_end_marks(&mut full, lookup, marks).unwrap();
        Some(full)
    }

    /// Every glyph of a font built on demand, against its whole canvas
    /// cell by cell, and the widths both set: the number of glyphs, or
    /// `None` when the font doesn't load, isn't plain or is over the limit.
    fn compare_on_demand(text: &[u8]) -> Option<usize> {
        let mut f = decode(text).unwrap();
        let header = Header::parse(f.gets().unwrap_or_default()).ok()?;
        for _ in 0..header.comment_lines {
            if f.gets().is_none() {
                break;
            }
        }
        let (lookup, data) = read_glyphs(&mut f, header.height).ok()?;
        let marks = Marks {
            hardblank: header.hardblank,
            max_length: header.max_length,
            height: header.height,
        };
        let mut whole_lookup = lookup.clone();
        let full = whole_canvas(&data, &mut whole_lookup, marks);
        let scanned = OnDemand::scan(data, marks);
        let Some(full) = full else {
            assert_eq!(
                scanned.err(),
                Some(TooLarge),
                "the import is over the limit"
            );
            return None;
        };
        let mut plain = scanned.unwrap().ok()?;
        assert_eq!((plain.width, plain.height), (full.width(), full.height()));
        let mut lazy_lookup = lookup.clone();
        let h = header.height;
        for slot in 0..lookup.len() {
            let top = i32::try_from(slot).unwrap() * h;
            let cv = plain.glyph(slot, top, &mut lazy_lookup).unwrap();
            // The glyph's rows from the handle, and the canvas's first row
            // (blit reads it for the right edge) at the top.
            let start = cv.handle().1;
            let own = (full.height() - top).clamp(0, h);
            assert_eq!((cv.width(), cv.height()), (full.width(), start + own));
            let mut pairs: Vec<(i32, i32)> = (0..own).map(|k| (start + k, top + k)).collect();
            pairs.push((0, 0));
            for (r, j) in pairs {
                for x in -1..=full.width() {
                    let (cell, whole) = (
                        (cv.get_char(x, r), cv.get_attr(x, r)),
                        (full.get_char(x, j), full.get_attr(x, j)),
                    );
                    assert_eq!(cell, whole, "slot {slot}, row {j}, column {x}");
                }
            }
            assert_eq!(cv.curattr(), full.curattr());
        }
        assert_eq!(lazy_lookup, whole_lookup);
        Some(lookup.len())
    }

    /// The fixture fonts' bytes, every font of `tests/fixtures`.
    fn fixture_fonts() -> Vec<Vec<u8>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut fonts = Vec::new();
        for sub in ["fonts", "here", "here/alt"] {
            let mut names: Vec<_> = std::fs::read_dir(dir.join(sub))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "flf" || e == "tlf"))
                .collect();
            names.sort();
            fonts.extend(names.into_iter().map(|n| std::fs::read(n).unwrap()));
        }
        fonts
    }

    /// Glyphs built on demand hold the whole canvas's cells: the fixture
    /// fonts, seeded mutations of them kept plain, a font of height 0 and
    /// one whose rows are all cut at a NUL.
    #[test]
    fn glyphs_built_on_demand_match_the_whole_canvas() {
        let pool: &[&[u8]] = &[
            b"\n",
            b"\n\n",
            b"#",
            b"@",
            b"$",
            b" ",
            b"x",
            "\u{2588}".as_bytes(),
            "\u{65e5}".as_bytes(),
            "\u{1f642}".as_bytes(),
            b"\xc3",
            b"\xe2",
            b"\xf0",
            b"\x80",
            b"\xa0",
            b"\xff",
            b"\xfe",
            b"\x00",
            b"\x01",
            b"\x7f",
            b"\xf8\x80",
            "\u{a0}".as_bytes(),
            b"$$",
            b"##\n",
            b"@@\n",
        ];
        let mut rng = fastrand::Rng::with_seed(7);
        let (mut glyphs, mut fonts) = (0, 0);
        let mut texts = Vec::new();
        for raw in fixture_fonts() {
            let mut lines = decode(&raw).unwrap();
            let mut text = Vec::new();
            while let Some(line) = lines.gets() {
                text.extend_from_slice(line);
            }
            let rounds = if text.len() > 100_000 { 3 } else { 40 };
            for round in 0..=rounds {
                let mut t = text.clone();
                if round > 0 {
                    for _ in 0..rng.usize(1..12) {
                        let at = rng.usize(..=t.len());
                        if rng.bool() && at < t.len() {
                            t.remove(at);
                        } else {
                            let insert = pool[rng.usize(..pool.len())];
                            t.splice(at..at, insert.iter().copied());
                        }
                    }
                    t.retain(|b| !matches!(b, b'\r' | b'\t' | 0x08 | 0x0c | 0x1b));
                }
                texts.push(t);
            }
        }
        texts.push(b"flf2a$ 0 0 4 -1 0\n1\n2\n".to_vec());
        let mut nul = "flf2a$ 2 1 4 -1 0\n".to_owned();
        nul.push_str(&"\0x#\n".repeat(2 * 102));
        texts.push(nul.into_bytes());
        for t in &texts {
            if let Some(n) = compare_on_demand(t) {
                glyphs += n;
                fonts += 1;
            }
        }
        assert!(fonts > 500, "{fonts} plain fonts compared, {glyphs} glyphs");
        // Both edge fonts are plain, with an empty canvas.
        for t in &texts[texts.len() - 2..] {
            assert!(compare_on_demand(t).is_some());
        }
    }

    /// The scan finds sb's limit where the import does, at and past its
    /// edges.
    #[test]
    fn the_scan_meets_the_limit_where_the_import_does() {
        let m = MAX_CELLS;
        let marks = Marks {
            hardblank: u32::from(b'$'),
            max_length: 10,
            height: 1,
        };
        let wide = |n: usize| "\u{65e5}".repeat(n);
        let mut over = 0;
        for data in [
            b"\n".repeat(m - 1),
            b"\n".repeat(m),
            b"x".repeat(m),
            b"x".repeat(m + 1),
            [b"x".repeat(m / 2).as_slice(), b"\n"].concat(),
            [b"x".repeat(m / 2).as_slice(), b"\nx"].concat(),
            [b"\n".repeat(m / 2 - 1).as_slice(), b"xx"].concat(),
            [b"\n".repeat(m / 2).as_slice(), b"xx"].concat(),
            [b"\n".repeat(1023).as_slice(), wide(2048).as_bytes()].concat(),
            [b"\n".repeat(1023).as_slice(), wide(2049).as_bytes()].concat(),
        ] {
            let mut full = Canvas::new(0, 0).unwrap();
            let imported = import::utf8(&mut full, &data);
            match OnDemand::scan(data, marks) {
                Ok(Ok(plain)) => {
                    assert_eq!(imported, Ok(()));
                    assert_eq!((plain.width, plain.height), (full.width(), full.height()));
                }
                Ok(Err(_)) => panic!("the data is plain"),
                Err(TooLarge) => {
                    assert_eq!(imported, Err(TooLarge));
                    over += 1;
                }
            }
        }
        assert_eq!(over, 4);
    }

    #[test]
    fn a_font_with_a_byte_the_importer_acts_on_is_imported_whole() {
        assert!(matches!(load(&font("-1")).glyphs, Glyphs::OnDemand(_)));
        for byte in ["\r", "\t", "\u{8}", "\u{c}", "\u{1b}"] {
            let text =
                String::from_utf8(font("-1"))
                    .unwrap()
                    .replacen("AA#", &format!("A{byte}#"), 1);
            let f = load(text.as_bytes());
            assert!(matches!(f.glyphs, Glyphs::Whole(_)), "{byte:?}");
        }
    }

    /// `font`'s canvas has 207 rows of 4 cells, 828: the space's glyph
    /// takes its own two rows, every other glyph the first row as well.
    #[test]
    fn glyphs_are_built_until_they_would_outgrow_the_whole_canvas() {
        let mut f = load(&font("-1"));
        let mut cv = Canvas::new(0, 0).unwrap();
        let cells = |f: &FigFont| match &f.glyphs {
            Glyphs::OnDemand(plain) => Some(plain.cells),
            Glyphs::Whole(_) => None,
        };
        f.put(&mut cv, u32::from(' ')).unwrap();
        assert_eq!(cells(&f), Some(8));
        let mut f = load(&font("-1"));
        for ch in 33..=101 {
            f.put(&mut cv, ch).unwrap();
        }
        assert_eq!(cells(&f), Some(828));
        // A glyph built already takes nothing more.
        f.put(&mut cv, 33).unwrap();
        assert_eq!(cells(&f), Some(828));
        f.put(&mut cv, 102).unwrap();
        assert_eq!(cells(&f), None);
    }

    /// Titles drawn from glyphs built on demand, the import whole once
    /// they would outgrow it, are the titles of the whole canvas.
    #[test]
    fn a_title_draws_the_same_from_glyphs_built_on_demand() {
        let title: Vec<u32> = (32..127)
            .chain(GERMAN)
            .chain([0x263a, 0x2588, 0x65e5])
            .collect();
        let draw = |f: &mut FigFont, chars: &[u32]| {
            let mut cv = Canvas::new(0, 0).unwrap();
            for &ch in chars {
                f.put(&mut cv, ch).unwrap();
            }
            f.flush(&mut cv).unwrap();
            cv
        };
        let mut compared = 0;
        for raw in fixture_fonts() {
            for (mode, width) in [(HMode::Default, 80), (HMode::Smush, 20), (HMode::Kern, 200)] {
                let load = || FigFont::load(decode(&raw).unwrap(), mode, width).ok()?.ok();
                let (Some(mut plain), Some(mut whole)) = (load(), load()) else {
                    continue;
                };
                if let Glyphs::OnDemand(p) = &whole.glyphs {
                    let fontcv = p.whole(&mut whole.lookup).unwrap();
                    whole.glyphs = Glyphs::Whole(fontcv);
                    compared += 1;
                }
                for chars in [&title[..7], &title[..]] {
                    let (a, b) = (draw(&mut plain, chars), draw(&mut whole, chars));
                    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
                    for y in 0..a.height() {
                        assert_eq!(a.row(y), b.row(y));
                    }
                }
            }
        }
        assert!(compared > 100, "{compared}");
    }

    #[test]
    fn bad_fonts_dont_load() {
        let load = |data: &[u8]| FigFont::load(decode(data).unwrap(), HMode::Default, 80).unwrap();
        assert!(load(b"nope\n").is_err());
        assert!(load(b"flf2a$ 2 1 4\n").is_err());
        assert!(load(b"flf2a$ 2 1 4 64 0\n").is_err());
        assert!(load(b"flf2a$ 300 1 4 0 0\n").is_err());
        assert!(load(b"flf2a$ 2 1 4 0 0\nx#\n").is_err());
        // A code tag must start with a digit.
        let mut tagged = font("-1");
        tagged.extend_from_slice(b"x41\nOO#\nOO##\n");
        assert!(load(&tagged).is_err());
    }
}
