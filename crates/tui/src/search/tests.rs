use ratatui::style::{Color, Modifier};

use super::*;

fn found<'a>(plain: &'a str, query: &str) -> Vec<&'a str> {
    matches(plain, query)
        .into_iter()
        .map(|m| &plain[m])
        .collect()
}

#[test]
fn lower_case_matches_any_case_and_capitals_match_exactly() {
    let plain = "Error: error ERROR eRRor";
    assert_eq!(found(plain, "error"), ["Error", "error", "ERROR", "eRRor"]);
    assert_eq!(found(plain, "Error"), ["Error"]);
    assert_eq!(found(plain, "ERROR"), ["ERROR"]);
    assert_eq!(found(plain, "rr"), ["rr", "rr", "RR", "RR"]);
}

#[test]
fn several_matches_in_a_line_and_none_overlapping() {
    assert_eq!(matches("aaaa", "aa"), [0..2, 2..4]);
    assert_eq!(matches("a.b.c", "."), [1..2, 3..4]);
    assert_eq!(matches("abc", ""), Vec::<Range<usize>>::new());
    assert_eq!(matches("abc", "x"), Vec::<Range<usize>>::new());
}

/// Lowering can change a character's length (`İ` lowers to `i̇`, two
/// characters; `K`, the Kelvin sign, to one byte): the ranges are of
/// the text as shown.
#[test]
fn a_caseless_match_is_a_range_of_the_shown_text() {
    let plain = "xİy KELVIN \u{212A}m";
    assert_eq!(found(plain, "i̇y"), ["İy"]);
    assert_eq!(found(plain, "km"), ["\u{212A}m"]);
    assert_eq!(found(plain, "kelvin"), ["KELVIN"]);
    // A query that starts inside a lowered character's expansion
    // takes the whole character.
    assert_eq!(found("İ", "\u{307}"), ["İ"]);
}

/// ASCII text matches as the mapped path matches it, whatever the
/// query: one that lowers to ASCII (the Kelvin sign to `k`) finds the
/// same ranges, one that doesn't finds none.
#[test]
fn ascii_text_matches_as_the_mapped_path_does() {
    let texts = [
        "",
        "plain lower case",
        "Error: error ERROR eRRor",
        "GET /api/v1/Items?Page=2 HTTP/1.1 200 \t KM km Km",
        "aaaa",
    ];
    let queries = [
        "e",
        "error",
        "rr",
        "km",
        "\u{212A}m",
        "i\u{307}",
        "aa",
        "/api",
        "x",
        "é",
    ];
    for plain in texts {
        for query in queries {
            assert_eq!(
                caseless_matches(plain, query),
                mapped_matches(plain, query),
                "{plain:?} {query:?}"
            );
        }
    }
    // The Kelvin sign is upper case, so `matches` takes it exactly;
    // ignoring case it lowers to `k`.
    assert_eq!(caseless_matches("KM km", "\u{212A}m"), [0..2, 3..5]);
    assert_eq!(found("Café CAFÉ", "café"), ["Café", "CAFÉ"]);
}

fn hit() -> Style {
    Style::new().bg(Color::Yellow)
}

fn pieces(line: &TextLine<'_>) -> Vec<(String, Style)> {
    line.spans
        .iter()
        .map(|s| (s.content.to_string(), s.style))
        .collect()
}

/// A match across a span boundary is highlighted whole: each side of
/// it patched, its own colour kept beneath.
#[test]
fn a_match_across_styled_spans_highlights_whole() {
    let green = Style::new().fg(Color::Green);
    let mut line = TextLine::from(vec![
        Span::styled("[Info]", green),
        Span::raw(" Housekeeping: done"),
    ]);
    highlight(&mut line, "info] house", hit());
    assert_eq!(
        pieces(&line),
        [
            ("[".into(), green),
            ("Info]".into(), green.patch(hit())),
            (" House".into(), hit()),
            ("keeping: done".into(), Style::new()),
        ]
    );
}

#[test]
fn every_match_is_highlighted_and_nothing_else_changes() {
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let mut line = TextLine::from(vec![Span::styled("ab ab", bold), Span::raw(" ab")]);
    highlight(&mut line, "ab", hit());
    assert_eq!(
        pieces(&line),
        [
            ("ab".into(), bold.patch(hit())),
            (" ".into(), bold),
            ("ab".into(), bold.patch(hit())),
            (" ".into(), Style::new()),
            ("ab".into(), hit()),
        ]
    );
    let mut untouched = TextLine::from(vec![Span::raw("nothing here")]);
    highlight(&mut untouched, "zz", hit());
    assert_eq!(pieces(&untouched), [("nothing here".into(), Style::new())]);
}

#[test]
fn compiled_query_count_covers_ascii_unicode_and_edge_cases() {
    assert_eq!(Query::default(), Query::new(""));
    assert!(Query::default().is_empty());
    assert!(Query::new("").is_empty());
    assert!(!Query::new("a").is_empty());
    for (plain, query) in [
        ("Error: error ERROR eRRor", "error"),
        ("Error: error ERROR eRRor", "Error"),
        ("abc", "abc"),
        ("ABC", "abc"),
        ("aaaa", "aa"),
        ("abc", ""),
        ("abc", "abcd"),
        ("ascii only", "é"),
        ("xİy KELVIN \u{212A}m", "i̇y"),
        ("xİy KELVIN \u{212A}m", "km"),
        ("xİy KELVIN \u{212A}m", "kelvin"),
        ("Straße STRASSE", "ß"),
        ("ΟΔΥΣΣΕΥΣ σ ς", "σ"),
    ] {
        assert_eq!(
            Query::new(query).count(plain),
            matches(plain, query).len(),
            "plain={plain:?} query={query:?}"
        );
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..Default::default()
    })]
    #[test]
    fn compiled_query_count_matches_range_len(
        plain in "[a-zA-Z0-9 .:_\\-İß\u{212A}é\u{03A3}σς]{0,40}",
        query in "[a-zA-Z0-9 .:_\\-İß\u{212A}é\u{03A3}σς]{0,8}",
    ) {
        proptest::prop_assert_eq!(Query::new(&query).count(&plain), matches(&plain, &query).len());
    }
}

/// The count by std alone, to compare with: `match_indices`, and a byte
/// loop for ASCII text.
fn count_by_std(plain: &str, query: &str) -> usize {
    if query.is_empty() {
        return 0;
    }
    if query.chars().any(char::is_uppercase) {
        return plain.match_indices(query).count();
    }
    let needle = query.to_lowercase();
    if !plain.is_ascii() {
        let lowered: String = plain.chars().flat_map(char::to_lowercase).collect();
        return lowered.match_indices(&needle).count();
    }
    let (plain, needle) = (plain.as_bytes(), needle.as_bytes());
    let (mut count, mut i) = (0, 0);
    while i + needle.len() <= plain.len() {
        if plain[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            count += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..Default::default()
    })]
    /// Few characters, so most queries match and overlap themselves: any
    /// case, ASCII or not, lengths that change when lowered.
    #[test]
    fn the_count_is_what_std_counts(
        plain in "[aAbBkK @`\u{212A}İi\u{307}ßẞσςΣéÉ]{0,60}|[aAbB @`.]{0,80}",
        query in "[aAbBkK @`\u{212A}İi\u{307}ßẞσςΣéÉ]{0,3}|[ab @`.]{0,4}",
    ) {
        proptest::prop_assert_eq!(Query::new(&query).count(&plain), count_by_std(&plain, &query));
    }
}
