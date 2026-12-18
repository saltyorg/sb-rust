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
        let text = String::from_utf8(font("-1"))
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
