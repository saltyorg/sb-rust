#[test]
fn each_line_is_escaped_and_the_breaks_kept() {
    assert_eq!(
        super::escaped_lines("Saltbox: \u{1b}[31mx\n  a\tb"),
        "Saltbox: \\u{1b}[31mx\n  a\\tb"
    );
}
