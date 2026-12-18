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
