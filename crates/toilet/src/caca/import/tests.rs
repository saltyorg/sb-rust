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
