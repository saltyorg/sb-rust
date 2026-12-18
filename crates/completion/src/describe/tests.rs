use super::*;

fn candidate(value: &str, help: Option<&str>) -> CompletionCandidate {
    CompletionCandidate::new(value).help(help.map(|help| help.to_owned().into()))
}

#[test]
fn only_the_listing_types_list() {
    for comp_type in ["63", "33", "64"] {
        assert!(listing(Some(comp_type)), "{comp_type}");
    }
    for comp_type in ["9", "37", "42", "", "063", "x"] {
        assert!(!listing(Some(comp_type)), "{comp_type}");
    }
    assert!(!listing(None));
}

#[test]
fn names_are_padded_and_descriptions_kept_when_they_fit() {
    let candidates = [
        candidate("start", Some("Start it")),
        candidate("stop", Some("Stop it")),
    ];
    assert_eq!(
        described(&candidates, 80).expect("described"),
        ["start  (Start it)", "stop   (Stop it)"]
    );
}

/// The line fits the width less one: the room left after the longest
/// name and the four columns.
#[test]
fn a_long_description_is_cut_with_an_ellipsis() {
    let candidates = [
        candidate("ab", Some(&"x".repeat(40))),
        candidate("c", Some("short")),
    ];
    // 31 columns: 30 for the line, 2 + 4 for the name and decoration,
    // 24 for the description.
    let lines = described(&candidates, 31).expect("described");
    assert_eq!(
        lines,
        [
            format!("ab  ({}…)", "x".repeat(23)),
            "c   (short)".to_owned()
        ]
    );
    assert_eq!(measure_text_width(&lines[0]), 30);
    // Exactly the room: kept whole.
    let exact = [
        candidate("ab", Some(&"x".repeat(24))),
        candidate("c", Some("y")),
    ];
    assert_eq!(
        described(&exact, 31).expect("described")[0],
        format!("ab  ({})", "x".repeat(24))
    );
}

/// Fewer than 20 columns for descriptions: the names alone.
#[test]
fn a_narrow_terminal_gets_the_names() {
    let candidates = [candidate("ab", Some("one")), candidate("c", Some("two"))];
    // 2 + 4 + 20 + 1 = 27 columns is the narrowest that describes.
    assert!(described(&candidates, 27).is_some());
    assert!(described(&candidates, 26).is_none());
    assert!(described(&candidates, 0).is_none());
}

#[test]
fn one_candidate_or_one_without_help_gets_the_names() {
    assert!(described(&[candidate("update", Some("Update"))], 80).is_none());
    assert!(described(&[], 80).is_none());
    let mixed = [
        candidate("--no-cache", Some("Skip")),
        candidate("plex", None),
    ];
    assert!(described(&mixed, 80).is_none());
    let blank = [
        candidate("a", Some("A")),
        candidate("b", Some("  \nsecond")),
    ];
    assert!(described(&blank, 80).is_none());
}

/// Only the help's first line, trimmed; widths in display columns.
#[test]
fn first_lines_and_wide_characters() {
    let candidates = [candidate("a", Some(" one\ntwo")), candidate("b", Some("ü"))];
    assert_eq!(
        described(&candidates, 80).expect("described"),
        ["a  (one)", "b  (ü)"]
    );
    // A double-width character is two columns: it is cut whole.
    let wide = "界".repeat(30);
    let candidates = [candidate("a", Some(&wide)), candidate("b", Some("b"))];
    let lines = described(&candidates, 31).expect("described");
    // 30 - 1 - 4 = 25 columns: 12 characters (24 columns) and `…`.
    assert_eq!(lines[0], format!("a  ({}…)", "界".repeat(12)));
    assert!(measure_text_width(&lines[0]) <= 30, "{}", lines[0]);
    // A name wider in columns than in bytes pads by columns.
    let candidates = [candidate("界", Some("x")), candidate("abc", Some("y"))];
    assert_eq!(
        described(&candidates, 80).expect("described"),
        ["界   (x)", "abc  (y)"]
    );
}
