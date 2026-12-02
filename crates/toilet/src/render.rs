//! toilet 0.3's rendering (`src/render.c`, `src/term.c`, `src/figlet.c`,
//! `src/filter.c`; Copyright Sam Hocevar, WTFPL-2, with Debian's `center`
//! filter by Kirill Rekhov, WTFPL-2): the words or stdin fed character by
//! character to the font, each line flushed, filtered and exported.

use crate::caca::figfont::FigFont;
use crate::caca::{Canvas, TooLarge, charset::is_fullwidth, colour, export, import, transform};

/// The most output toilet's run may write: what sb-exec kept of a
/// child's stdout (toilet spec, "Limits").
pub(crate) const MAX_OUTPUT: usize = 1024 * 1024;

/// toilet's filters (`filter.c`'s `lookup[]`, and Debian's `center`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filter {
    Crop,
    Gay,
    Metal,
    Flip,
    Flop,
    Rotate180,
    Left,
    Right,
    Border,
    Center,
}

/// `lookup[]`'s names, in its order (`-F list` prints the described ones);
/// `rotate` is `180`'s undescribed alias.
pub(crate) const FILTERS: [(&str, Filter, Option<&str>); 11] = [
    ("crop", Filter::Crop, Some("crop unused blanks")),
    ("gay", Filter::Gay, Some("add a rainbow colour effect")),
    ("metal", Filter::Metal, Some("add a metallic colour effect")),
    ("flip", Filter::Flip, Some("flip horizontally")),
    ("flop", Filter::Flop, Some("flip vertically")),
    ("rotate", Filter::Rotate180, None),
    ("180", Filter::Rotate180, Some("rotate 180 degrees")),
    (
        "left",
        Filter::Left,
        Some("rotate 90 degrees counterclockwise"),
    ),
    ("right", Filter::Right, Some("rotate 90 degrees clockwise")),
    (
        "border",
        Filter::Border,
        Some("surround text with a border"),
    ),
    ("center", Filter::Center, Some("center the output text")),
];

/// `filter_add`: the filters named in `spec`, `:`-separated, matched
/// from the end of `lookup[]` by prefix; `Err` with the rest of `spec`
/// at an unknown name, for ``unknown filter near `…'``.
pub(crate) fn parse_filters(spec: &[u8], into: &mut Vec<Filter>) -> Result<(), Vec<u8>> {
    let mut rest = spec;
    loop {
        while rest.first() == Some(&b':') {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return Ok(());
        }
        let found = FILTERS
            .iter()
            .rev()
            .find(|(name, _, _)| rest.starts_with(name.as_bytes()));
        match found {
            Some(&(name, filter, _)) if matches!(rest.get(name.len()), None | Some(b':')) => {
                into.push(filter);
                rest = &rest[name.len()..];
            }
            _ => return Err(rest.to_vec()),
        }
    }
}

/// The export formats sb keeps (toilet spec, "Decisions", 4): libcaca's names
/// and descriptions, in its list's order.
pub(crate) const EXPORTS: [(&str, Export, &str); 3] = [
    ("ansi", Export::Ansi, "ANSI"),
    ("utf8", Export::Utf8, "UTF-8 with ANSI escape codes"),
    (
        "utf8cr",
        Export::Utf8Cr,
        "UTF-8 with ANSI escape codes and MS-DOS \\r",
    ),
];

/// A terminal export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Export {
    Ansi,
    Utf8,
    Utf8Cr,
}

/// The font driver: `term.c`'s or `figlet.c`'s.
#[derive(Debug)]
pub(crate) enum Font {
    Term(Term),
    Fig(Box<FigFont>),
}

/// `term.c`'s state (toilet's `unsigned int`s).
#[derive(Debug)]
pub(crate) struct Term {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    ew: u32,
    eh: u32,
}

impl Term {
    pub(crate) fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            ew: 16,
            eh: 2,
        }
    }
}

/// toilet's context: the font, its canvas, the filters and the output.
#[derive(Debug)]
pub(crate) struct Context {
    pub(crate) font: Font,
    pub(crate) cv: Canvas,
    pub(crate) term_width: u32,
    pub(crate) filters: Vec<Filter>,
    pub(crate) export: Export,
    pub(crate) out: Vec<u8>,
}

/// i32 from toilet's `unsigned int`, as C converts it.
fn as_int(v: u32) -> i32 {
    i32::from_le_bytes(v.to_le_bytes())
}

impl Context {
    /// `feed_tiny` or `feed_figlet`.
    fn feed(&mut self, ch: u32, attr: u32) -> Result<(), TooLarge> {
        match &mut self.font {
            Font::Fig(font) => font.put(&mut self.cv, ch),
            Font::Term(t) => {
                match ch {
                    0x0d => return Ok(()),
                    0x0a => {
                        t.x = 0;
                        t.y = t.y.wrapping_add(1);
                        return Ok(());
                    }
                    0x09 => {
                        t.x = (t.x & !7).wrapping_add(8);
                        return Ok(());
                    }
                    _ => {}
                }
                if t.x != 0 && t.x.wrapping_add(1) > self.term_width {
                    t.x = 0;
                    t.y = t.y.wrapping_add(1);
                }
                if t.x.wrapping_add(1) > t.w {
                    t.w = t.x.wrapping_add(1).min(self.term_width);
                    if t.w > t.ew {
                        t.ew = t.ew.wrapping_add(t.ew / 2);
                    }
                }
                if t.y.wrapping_add(1) > t.h {
                    t.h = t.y.wrapping_add(1);
                    if t.h > t.eh {
                        t.eh = t.eh.wrapping_add(t.eh / 2);
                    }
                }
                self.cv.set_attr(attr);
                self.cv.resize(as_int(t.ew), as_int(t.eh))?;
                self.cv.put_char(as_int(t.x), as_int(t.y), ch);
                t.x = t.x.wrapping_add(1);
                Ok(())
            }
        }
    }

    /// `render_flush`: the line flushed from the font, filtered, exported.
    fn flush(&mut self) -> Result<(), TooLarge> {
        let mut torender = match &mut self.font {
            Font::Term(t) => {
                // flush_tiny: the font's canvas is the line; a new one for
                // the next.
                let mut line = std::mem::replace(&mut self.cv, Canvas::new(16, 2)?);
                line.resize(as_int(t.w), as_int(t.h))?;
                *t = Term::new();
                line
            }
            Font::Fig(font) => {
                font.flush(&mut self.cv)?;
                let mut line = Canvas::new(self.cv.width(), self.cv.height())?;
                line.blit(0, 0, &self.cv);
                self.cv.resize(0, 0)?;
                line
            }
        };
        for filter in self.filters.clone() {
            apply(filter, &mut torender, self.term_width)?;
        }
        match self.export {
            Export::Ansi => export::ansi(&torender, &mut self.out, MAX_OUTPUT),
            Export::Utf8Cr => export::utf8(&torender, true, &mut self.out, MAX_OUTPUT),
            Export::Utf8 => export::utf8(&torender, false, &mut self.out, MAX_OUTPUT),
        }
        if self.out.len() > MAX_OUTPUT {
            return Err(TooLarge);
        }
        Ok(())
    }

    /// Feeds the cells of `line`'s first row, a fullwidth character's
    /// right half skipped, as `render_list` and `render_stdin` do.
    fn feed_row(&mut self, line: &Canvas) -> Result<(), TooLarge> {
        let mut i = 0;
        while i < line.width() {
            let ch = line.get_char(i, 0);
            self.feed(ch, line.get_attr(i, 0))?;
            if is_fullwidth(ch) {
                i += 1;
            }
            i += 1;
        }
        Ok(())
    }

    /// `render_list`: the words joined by single spaces, a `\n` in a
    /// word ending the line there.
    pub(crate) fn render_list(&mut self, words: &[Vec<u8>]) -> Result<(), TooLarge> {
        let mut cv = Canvas::new(0, 0)?;
        for (j, word) in words.iter().enumerate() {
            if j > 0 {
                self.feed(u32::from(b' '), 0)?;
            }
            // strlen: a word ends at its first NUL (none come from argv).
            let mut parser = &word[..word.iter().position(|&b| b == 0).unwrap_or(word.len())];
            loop {
                let cr = parser.iter().position(|&b| b == b'\n');
                let len = cr.map_or(parser.len(), |c| c + 1);
                cv.resize(0, 0)?;
                import::utf8(&mut cv, &parser[..len])?;
                self.feed_row(&cv)?;
                if cr.is_none() {
                    break;
                }
                parser = &parser[len..];
                self.flush()?;
            }
        }
        self.flush()
    }

    /// `render_stdin`: `fgets` pieces of at most 1023 bytes (a longer line
    /// is cut there), each cut at a NUL as `strlen` cuts it, each rendered
    /// and flushed as a line.
    pub(crate) fn render_stdin(&mut self, stdin: &[u8]) -> Result<(), TooLarge> {
        let mut cv = Canvas::new(0, 0)?;
        let mut rest = stdin;
        while !rest.is_empty() {
            let mut len = rest.len().min(1023);
            if let Some(nl) = rest[..len].iter().position(|&b| b == b'\n') {
                len = nl + 1;
            }
            let piece = &rest[..len];
            rest = &rest[len..];
            let piece = &piece[..piece.iter().position(|&b| b == 0).unwrap_or(piece.len())];
            cv.resize(0, 0)?;
            import::utf8(&mut cv, piece)?;
            self.feed_row(&cv)?;
            self.flush()?;
        }
        Ok(())
    }
}

/// One filter on the line's canvas (`filter.c`; toilet's `cx->lines`
/// is never counted up, so it is 0 here).
fn apply(filter: Filter, cv: &mut Canvas, term_width: u32) -> Result<(), TooLarge> {
    match filter {
        Filter::Crop => crop(cv),
        Filter::Gay => {
            const RAINBOW: [u8; 6] = [
                colour::LIGHTMAGENTA,
                colour::LIGHTRED,
                colour::YELLOW,
                colour::LIGHTGREEN,
                colour::LIGHTCYAN,
                colour::LIGHTBLUE,
            ];
            recolour(cv, |x, y| {
                RAINBOW[usize::try_from((x / 2 + y) % 6).unwrap_or(0)]
            });
            Ok(())
        }
        Filter::Metal => {
            const PALETTE: [u8; 4] = [
                colour::LIGHTBLUE,
                colour::BLUE,
                colour::LIGHTGRAY,
                colour::DARKGRAY,
            ];
            recolour(cv, |x, y| {
                PALETTE[usize::try_from(y.midpoint(x / 8) % 4).unwrap_or(0)]
            });
            Ok(())
        }
        Filter::Flip => {
            transform::flip(cv);
            Ok(())
        }
        Filter::Flop => {
            transform::flop(cv);
            Ok(())
        }
        Filter::Rotate180 => {
            transform::rotate_180(cv);
            Ok(())
        }
        Filter::Left => transform::rotate_left(cv),
        Filter::Right => transform::rotate_right(cv),
        Filter::Border => {
            let (w, h) = (cv.width(), cv.height());
            let (w2, h2) = (
                w.checked_add(2).ok_or(TooLarge)?,
                h.checked_add(2).ok_or(TooLarge)?,
            );
            cv.set_boundaries(-1, -1, w2, h2)?;
            cv.draw_cp437_box(0, 0, w2, h2);
            Ok(())
        }
        Filter::Center => {
            // Debian's filter_center: the width from fd 1 when it is a
            // terminal, which under sb it never is (toilet spec, "Decisions", 5).
            let (w, h) = (cv.width(), cv.height());
            let max_width = as_int(term_width);
            let offset = max_width.wrapping_sub(w) / 2;
            if offset > 0 {
                let mut new = Canvas::new(max_width, h)?;
                new.blit(offset, 0, cv);
                *cv = new;
            }
            Ok(())
        }
    }
}

/// `filter_crop`.
fn crop(cv: &mut Canvas) -> Result<(), TooLarge> {
    let (w, h) = (cv.width(), cv.height());
    let (mut xmin, mut xmax, mut ymin, mut ymax) = (w, 0, h, 0);
    for y in 0..h {
        for x in 0..w {
            if cv.get_char(x, y) != u32::from(b' ') {
                xmin = xmin.min(x);
                xmax = xmax.max(x);
                ymin = ymin.min(y);
                ymax = ymax.max(y);
            }
        }
    }
    if xmax < xmin || ymax < ymin {
        return Ok(());
    }
    cv.set_boundaries(xmin, ymin, xmax - xmin + 1, ymax - ymin + 1)
}

/// `filter_gay` and `filter_metal`: each cell that isn't a space put again
/// in the colour `pick` gives its position.
fn recolour(cv: &mut Canvas, pick: impl Fn(i32, i32) -> u8) {
    for y in 0..cv.height() {
        for x in 0..cv.width() {
            let ch = cv.get_char(x, y);
            if ch == u32::from(b' ') {
                continue;
            }
            cv.set_color_ansi(pick(x, y), colour::TRANSPARENT);
            cv.put_char(x, y, ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_parse_by_prefix_from_the_end() {
        let mut list = Vec::new();
        parse_filters(b"crop:gay::border", &mut list).unwrap();
        assert_eq!(list, [Filter::Crop, Filter::Gay, Filter::Border]);
        assert_eq!(
            parse_filters(b"crop:bogus", &mut list),
            Err(b"bogus".to_vec())
        );
        assert_eq!(parse_filters(b"cropx", &mut list), Err(b"cropx".to_vec()));
        let mut rotate = Vec::new();
        parse_filters(b"rotate", &mut rotate).unwrap();
        assert_eq!(rotate, [Filter::Rotate180]);
    }

    fn term(width: u32) -> Context {
        Context {
            font: Font::Term(Term::new()),
            cv: Canvas::new(0, 0).unwrap(),
            term_width: width,
            filters: Vec::new(),
            export: Export::Utf8,
            out: Vec::new(),
        }
    }

    #[test]
    fn the_term_font_wraps_at_the_width() {
        let mut cx = term(3);
        cx.render_list(&[b"abcde".to_vec()]).unwrap();
        assert_eq!(cx.out, b"abc\nde \n");
    }

    #[test]
    fn stdin_is_cut_into_lines_and_pieces() {
        let mut cx = term(80);
        cx.render_stdin(b"ab\ncd").unwrap();
        assert_eq!(cx.out, b"ab\ncd\n");
        let mut long = term(2000);
        long.render_stdin(&[b'x'; 1030]).unwrap();
        assert_eq!(long.out.len(), 1023 + 1 + 7 + 1);
    }

    #[test]
    fn crop_and_border_and_center() {
        let mut cx = term(10);
        cx.filters = vec![Filter::Crop, Filter::Border];
        cx.render_list(&[b" a ".to_vec()]).unwrap();
        assert_eq!(String::from_utf8(cx.out).unwrap(), "┌─┐\n│a│\n└─┘\n");
        let mut centred = term(6);
        centred.filters = vec![Filter::Center];
        centred.render_list(&[b"ab".to_vec()]).unwrap();
        assert_eq!(centred.out, b"  ab  \n");
    }
}
