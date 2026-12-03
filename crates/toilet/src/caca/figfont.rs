//! `FIGfont`s as libcaca 0.99.beta20's `caca/figfont.c` reads and draws
//! them (Copyright Sam Hocevar, WTFPL-2): the header, the glyphs and their
//! code tags, the end marks taken off, and the rendering with libcaca's
//! six horizontal smushing rules, wrapping by glyph at the width. The
//! font's print direction is read and ignored, as upstream ignores it.

use std::collections::HashMap;

use super::charset::utf8_to_utf32;
use super::file::Lines;
use super::{Canvas, TooLarge, import};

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
    fontcv: Canvas,
    charcv: Canvas,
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
        let mut fontcv = Canvas::new(0, 0)?;
        import::utf8(&mut fontcv, &data)?;
        strip_end_marks(&mut fontcv, &mut lookup, &header)?;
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
            fontcv,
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
        let w = self.lookup[c].1;
        let h = self.height;
        let top = i32::try_from(c).map_err(|_| TooLarge)? * h;
        self.fontcv.set_handle(0, top);
        self.charcv.blit(0, 0, &self.fontcv);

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
                let tmpat = self.fontcv.get_attr(x, y + top);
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

/// The end marks taken off each row, scanning from the header's line
/// length leftwards (cells past the canvas read as spaces), each glyph's
/// width set from its first row with a mark, and hardblanks as U+00A0
/// until the flush.
fn strip_end_marks(
    fontcv: &mut Canvas,
    lookup: &mut [(u32, i32)],
    header: &Header,
) -> Result<(), TooLarge> {
    let rows = i32::try_from(lookup.len())
        .ok()
        .and_then(|n| n.checked_mul(header.height))
        .ok_or(TooLarge)?;
    // Rows past the canvas read as spaces and change nothing.
    for j in 0..rows.min(fontcv.height()) {
        let mut oldch = 0;
        for i in (0..header.max_length.min(fontcv.width())).rev() {
            let mut ch = fontcv.get_char(i, j);
            if ch == header.hardblank {
                ch = 0xa0;
                fontcv.put_char(i, j, ch);
            }
            if oldch != 0 && ch != oldch {
                let entry = usize::try_from(j / header.height)
                    .ok()
                    .and_then(|g| lookup.get_mut(g));
                if let Some(entry) = entry.filter(|e| e.1 == 0) {
                    entry.1 = i + 1;
                }
            } else if oldch != 0 && ch == oldch {
                fontcv.put_char(i, j, u32::from(b' '));
            } else if ch != u32::from(b' ') {
                oldch = ch;
                fontcv.put_char(i, j, u32::from(b' '));
            }
        }
    }
    Ok(())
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

    #[test]
    fn a_font_loads_its_glyphs_and_widths() {
        let f = FigFont::load(decode(&font("-1")).unwrap(), HMode::Default, 80)
            .unwrap()
            .unwrap();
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
