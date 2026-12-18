use super::*;

#[test]
fn line_ends_are_newlines_and_a_last_one_goes() {
    assert_eq!(lines("a\r\nb\rc\nd"), "a\nb\nc\nd");
    assert_eq!(lines("tok\r\n"), "tok");
    assert_eq!(lines("tok\n\n"), "tok\n");
    assert_eq!(lines(""), "");
}

/// Control characters a paste can carry are dropped; a tab stays.
#[test]
fn control_characters_are_dropped() {
    assert_eq!(lines("a\x1b[31mb\x07\x7fc\td\u{9b}e"), "a[31mbc\tde");
}

#[test]
fn a_one_line_box_gets_spaces() {
    assert_eq!(one_line("a\nb\r\nc\n"), "a b c");
    assert_eq!(one_line("rad\n"), "rad");
}
