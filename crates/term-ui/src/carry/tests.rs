use super::*;

fn left_on(lines: &[&str]) -> String {
    let mut open = Open::default();
    for line in lines {
        open.after(line);
    }
    open.render()
}

/// What a run of codes leaves on.
#[test]
fn the_codes_left_on() {
    assert_eq!(left_on(&["\x1b[31mred"]), "\x1b[31m");
    assert_eq!(left_on(&["\x1b[31mred\x1b[0m"]), "");
    assert_eq!(left_on(&["\x1b[31m", "\x1b[m"]), "");
    assert_eq!(left_on(&["\x1b[31m\x1b[0;4m"]), "\x1b[4m");
    assert_eq!(left_on(&["\x1b[4m\x1b[0;4m"]), "\x1b[4m");
    assert_eq!(left_on(&["\x1b[31;0m"]), "");
    assert_eq!(left_on(&["\x1b[31;m"]), "");
    assert_eq!(left_on(&["\x1b[31m\x1b[0:0m"]), "");
    assert_eq!(left_on(&["\x1b[31m\x1b[4m\x1b[24m"]), "\x1b[31m");
    assert_eq!(left_on(&["\x1b[21m\x1b[24m"]), "");
    assert_eq!(left_on(&["\x1b[5m\x1b[6m\x1b[25m"]), "");
    assert_eq!(left_on(&["\x1b[3m\x1b[23m\x1b[7m\x1b[27m"]), "");
    assert_eq!(left_on(&["\x1b[8m\x1b[28m\x1b[9m\x1b[29m"]), "");
    assert_eq!(left_on(&["\x1b[53m\x1b[55m"]), "");
    assert_eq!(left_on(&["\x1b[58;5;1m\x1b[59m"]), "");
    assert_eq!(left_on(&["\x1b[38:2::1:2:3m\x1b[31m"]), "\x1b[31m");
    assert_eq!(left_on(&["\x1b[48:5:1m\x1b[101m"]), "\x1b[101m");
    assert_eq!(left_on(&["\x1b[38:9m\x1b[38:9m"]), "\x1b[38:9m");
    assert_eq!(left_on(&["\x1b[38m\x1b[31m"]), "\x1b[38m\x1b[31m");
    assert_eq!(left_on(&["\x1b[99;5;1m"]), "\x1b[99m\x1b[5m\x1b[1m");
    assert_eq!(left_on(&["\x1b[1;31m\x1b[39m"]), "\x1b[1m");
    assert_eq!(left_on(&["\x1b[1;31m\x1b[22m"]), "\x1b[31m");
    assert_eq!(left_on(&["\x1b[60m"]), "\x1b[60m");
}

/// Distinct compound SGRs and unknown SGRs stay bounded rather than
/// accumulating without limit.
#[test]
fn compound_and_unknown_sgrs_stay_bounded() {
    let mut open = Open::default();
    for n in 0..200 {
        open.after(&format!("\x1b[1;38;5;{n}m"));
    }
    assert_eq!(open.render(), "\x1b[1m\x1b[38;5;199m");

    let mut unknown = Open::default();
    for n in 60..80 {
        unknown.after(&format!("\x1b[{n}m"));
    }
    assert_eq!(unknown.0.len(), MAX_OTHER);
}

/// A pipe's lines: what one leaves on opens the next (including 8-bit CSI
/// `\u{9b}`); a line with no escape and nothing open is as given; a full
/// reset ends the carry.
#[test]
fn a_pipes_carry_opens_its_next_line() {
    let mut carry = Carry::default();
    assert_eq!(carry.line(b"plain\t".to_vec()), b"plain\t");
    assert_eq!(carry.line(b"\x1b[31mone".to_vec()), b"\x1b[31mone");
    assert_eq!(carry.line(b"two".to_vec()), b"\x1b[31mtwo");
    assert_eq!(
        carry.line(b"three\x1b[0m after".to_vec()),
        b"\x1b[31mthree\x1b[0m after"
    );
    assert_eq!(carry.line(b"four".to_vec()), b"four");
    assert_eq!(
        carry.line(b"\x1b]0;title\x07five".to_vec()),
        b"five",
        "an escape other than an SGR goes, as on the screen"
    );
    assert_eq!(carry.line("\u{9b}41mred".into()), b"\x1b[41mred");
    assert_eq!(carry.line(b"still red".to_vec()), b"\x1b[41mstill red");
}
