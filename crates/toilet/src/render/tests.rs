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
