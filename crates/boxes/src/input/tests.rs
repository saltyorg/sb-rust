use super::*;

fn design(indentmode: char) -> Design {
    Design {
        indentmode,
        ..Design::default()
    }
}

fn texts(input: &Input) -> Vec<String> {
    input.lines.iter().map(|l| l.mem.iter().collect()).collect()
}

#[test]
fn lines_lose_their_common_indent_and_trailing_blanks() {
    let input = analyze(b"   ab  \n\n     c\t\n", &design('b')).unwrap();
    assert_eq!(texts(&input), vec!["ab", "", "  c"]);
    assert_eq!(
        (input.indent, input.maxline, input.final_newline),
        (3, 3, true)
    );
}

#[test]
fn text_indent_mode_keeps_it() {
    let input = analyze(b"  a\n    b", &design('t')).unwrap();
    assert_eq!(texts(&input), vec!["  a", "    b"]);
    assert_eq!(
        (input.indent, input.maxline, input.final_newline),
        (2, 5, false)
    );
}

#[test]
fn empty_and_blank_texts() {
    assert_eq!(analyze(b"", &design('b')).unwrap(), Input::default());
    let blank = analyze(b"\n\n", &design('b')).unwrap();
    assert_eq!((blank.lines.len(), blank.indent, blank.maxline), (2, 0, 0));
}

#[test]
fn tabs_expand_and_long_lines_split_like_fgets() {
    let input = analyze(b"\tx\n", &design('n')).unwrap();
    assert_eq!(texts(&input), vec!["x"], "the tab's 8 columns are indent");
    let long = vec![b'x'; 16_384];
    let input = analyze(&long, &design('b')).unwrap();
    assert_eq!(input.lines.len(), 2);
    assert_eq!(
        input.lines[0].num_columns, 16_370,
        "cut as expand_tabs_into cuts"
    );
    assert_eq!(input.lines[1].num_columns, 1);
}

#[test]
fn a_nul_ends_its_line_and_crs_count_as_breaks() {
    let input = analyze(b"a\0b\n", &design('b')).unwrap();
    assert_eq!(texts(&input), vec!["a"]);
    assert!(!input.final_newline);
    let input = analyze(b"a\r", &design('b')).unwrap();
    assert!(input.final_newline);
}

#[test]
fn invalid_utf8_reads_as_question_marks_and_controls_are_refused() {
    let input = analyze(b"a\xffb\xe2\x82x\n", &design('b')).unwrap();
    assert_eq!(texts(&input), vec!["a?b?x"]);
    assert_eq!(
        analyze(b"a\x01b", &design('b')),
        Err(Fault::Illegal('\u{1}'))
    );
}

#[test]
fn many_lines_share_the_least_indent() {
    let input = analyze("\u{3000}x\n  y\n".as_bytes(), &design('b')).unwrap();
    assert_eq!(input.indent, 2);
    assert_eq!(get_indent(&[]), 0);
}
