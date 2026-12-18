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
