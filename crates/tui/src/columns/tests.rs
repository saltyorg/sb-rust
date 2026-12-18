use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::widgets::{Paragraph, Widget as _};

use super::*;

/// `text` drawn `width` wide and `rows` high, scrolled to `column`.
fn scrolled(text: &Text<'_>, rows: u16, width: u16, column: u16) -> Buffer {
    let area = Rect::new(0, 0, width, rows);
    let mut buffer = Buffer::empty(area);
    Paragraph::new(text.clone())
        .scroll((0, column))
        .render(area, &mut buffer);
    buffer
}

/// `text`'s lines cut at `column` for `width`, with marks through
/// `reach`, drawn from their first column.
fn cut(text: &Text<'_>, rows: u16, width: u16, column: u16, reach: usize) -> Buffer {
    let marks = Marks::new(text, width, reach);
    let lines: Vec<_> = (0..usize::from(rows))
        .map(|row| marks.cut(text, row, usize::from(column)))
        .collect();
    let cut = Text {
        lines,
        style: text.style,
        alignment: text.alignment,
    };
    let area = Rect::new(0, 0, width, rows);
    let mut buffer = Buffer::empty(area);
    Paragraph::new(cut).render(area, &mut buffer);
    buffer
}

fn red() -> Style {
    Style::new().fg(Color::Red)
}

/// Lines with every kind of grapheme the cut must count as ratatui
/// does, in styled spans.
fn tricky() -> Text<'static> {
    let long_wide = "日本語のログ".repeat(30);
    let long_mixed = "é👩‍💻a🇩🇰🇸🇪ｶﾞ\u{200d}b\u{7}c".repeat(20);
    Text::from(vec![
        TextLine::from(vec![
            Span::raw("plain ascii ".repeat(30)),
            Span::styled("red", red()),
            Span::raw(""),
            Span::styled(long_wide.clone(), red().add_modifier(Modifier::BOLD)),
            Span::raw(" tail"),
        ]),
        TextLine::from(vec![
            Span::styled(long_mixed, red()),
            Span::raw("x"),
            Span::raw("\u{7}"),
            Span::raw("y\tz"),
        ])
        .style(Style::new().bg(Color::Blue)),
        TextLine::from(vec![
            Span::raw(long_wide),
            Span::raw("e\u{301}\u{301}"),
            Span::styled("\u{200b}".repeat(150), red()),
            Span::raw("end"),
        ]),
        TextLine::default(),
        TextLine::from("x".repeat(500)),
    ])
    .style(Style::new().add_modifier(Modifier::ITALIC))
}

/// The cut line drawn from its first column is the line scrolled to
/// the column: every cell and style, at every column through each
/// line's end and past it, in windows from one column wide, with
/// marks through the whole line and through the window's edge alone.
#[test]
fn a_cut_draws_as_the_scrolled_line() {
    let text = tricky();
    let longest = text.lines.iter().map(TextLine::width).max().unwrap_or(0);
    let last = u16::try_from(longest + 3).expect("short lines");
    for width in [1, 2, 3, 7, 40, 240] {
        for column in 0..=last {
            let scrolled = scrolled(&text, 5, width, column);
            let edge = usize::from(column) + usize::from(width);
            for reach in [usize::MAX, edge] {
                assert_eq!(
                    cut(&text, 5, width, column, reach),
                    scrolled,
                    "{width} wide at {column}, marks through {reach}"
                );
            }
        }
    }
}

/// A cut reaches about the window: up to the window's end in printable
/// ASCII, up to a mark's spacing past it elsewhere, wherever the
/// column is.
#[test]
fn a_cut_reaches_about_the_window() {
    let text = tricky();
    let marks = Marks::new(&text, 40, usize::MAX);
    for column in [0, 1, 100, 300, 360, 400, 499] {
        let ascii = marks.cut(&text, 4, column).width();
        assert_eq!(ascii, 40.min(500 - column), "at {column}");
        for row in 0..3 {
            let width = marks.cut(&text, row, column).width();
            assert!(width <= 40 + EVERY + 2, "row {row} at {column}: {width}");
        }
    }
    assert_eq!(marks.cut(&text, 9, 0), TextLine::default());
    // A printable ASCII span that starts past the first column ends
    // at the window's edge too.
    let later = Text::from(TextLine::from(vec![
        Span::raw("ab"),
        Span::styled("x".repeat(500), red()),
    ]));
    let marks = Marks::new(&later, 40, usize::MAX);
    for column in [1, 100, 300] {
        assert_eq!(marks.cut(&later, 0, column).width(), 40, "at {column}");
    }
}

/// Marks are each span's start and, outside printable ASCII, one every
/// [`EVERY`] columns, and their size counts them.
#[test]
fn marks_are_span_starts_and_every_so_many_columns() {
    let text = Text::from(TextLine::from(vec![
        Span::raw("ab"),
        Span::raw("日".repeat(100)),
        Span::raw("cd"),
    ]));
    let marks = Marks::new(&text, 80, usize::MAX);
    assert_eq!(marks.width(), 80);
    assert_eq!(marks.lines[0].stop, None);
    let starts: Vec<_> = marks.lines[0]
        .marks
        .iter()
        .map(|m| (m.column, m.span, m.byte, m.ascii))
        .collect();
    assert_eq!(
        starts,
        [
            (0, 0, 0, true),
            (2, 1, 0, false),
            (66, 1, 96, false),
            (130, 1, 192, false),
            (194, 1, 288, false),
            (202, 2, 0, true),
        ]
    );
    let kept = marks.lines[0].marks.capacity();
    assert!(kept >= 6);
    assert_eq!(marks.size(), size_of::<Row>() + kept * size_of::<Mark>());
    // Through column 100: the walk stops at the first grapheme there,
    // and through column 2 at the second span.
    let short = Marks::new(&text, 80, 100);
    assert_eq!(short.lines[0].marks.len(), 3);
    assert_eq!(short.lines[0].stop, Some((1, 147)));
    let shorter = Marks::new(&text, 80, 2);
    assert_eq!(shorter.lines[0].marks.len(), 1);
    assert_eq!(shorter.lines[0].stop, Some((1, 0)));
    assert_eq!(shorter.cut(&text, 0, 0).spans, [Span::raw("ab")]);
    // Graphemes of no width (U+200B, three bytes each) get a mark every
    // so many graphemes, so a cut never walks a long run of them.
    let run = Text::from(TextLine::from("\u{200b}".repeat(200)));
    let marks = Marks::new(&run, 80, usize::MAX);
    let starts: Vec<_> = marks.lines[0]
        .marks
        .iter()
        .map(|m| (m.column, m.byte))
        .collect();
    assert_eq!(starts, [(0, 0), (0, 192), (0, 384), (0, 576)]);
}
