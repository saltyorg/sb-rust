use super::*;

#[test]
fn one_line_keeps_the_first_line_trimmed() {
    // The tab expands to the next 8-column stop before the trim.
    assert_eq!(one_line(b"  a\tb \nsecond"), "a     b");
    assert_eq!(one_line(b"\x1b]0;title\x07x\x1b[31my"), "xy");
    assert_eq!(one_line(b""), "");
}

#[test]
fn first_line_keeps_its_spaces() {
    assert_eq!(first_line(b" a  \nb"), " a  ");
    assert_eq!(first_line(b"x\x1b[2Jy"), "xy");
    assert_eq!(first_line(b""), "");
}

#[test]
fn capped_cuts_at_the_limit() {
    let limit = sb_config::http::MAX_TEXT;
    let exact = "é".repeat(limit);
    assert_eq!(capped(&exact), exact);
    let long = format!("{exact}tail");
    assert_eq!(capped(&long), format!("{exact}…"));
    assert_eq!(capped(""), "");
}

#[test]
fn capped_painted_cuts_the_text_then_paints() {
    let limit = sb_config::http::MAX_TEXT;
    let paint = |text: &str| format!("<{text}>");
    let short = "a".repeat(limit - 1);
    assert_eq!(
        capped_painted(&[(&short, false), ("12", true)], paint),
        format!("{short}<1>…")
    );
    assert_eq!(
        capped_painted(&[(&short, false), ("1", true)], paint),
        format!("{short}<1>")
    );
    let full = "é".repeat(limit);
    assert_eq!(
        capped_painted(&[(&full, false), ("1", true)], paint),
        format!("{full}…")
    );
    assert_eq!(capped_painted(&[(&full, false), ("", true)], paint), full);
    assert_eq!(capped_painted(&[], paint), "");
}

#[test]
fn block_keeps_every_line_and_trims_the_whole() {
    assert_eq!(block(b"\n  first\x1b[2J\nsecond  \n\n"), "first\nsecond");
    assert_eq!(block(b" \x1b]0;t\x07 "), "");
}
