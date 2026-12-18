use sb_cli_core::theme::Palette;

use super::*;

const MESSAGE: &str = "## Feature Update\n\nA **bold** move, with `code`.\n\n\
                       - one\n- two\n\n```yaml\nsettings:\n  enabled: true\n```\n";

fn written(announcements: &[Announcement<'_>], theme: &Theme, width: Option<u16>) -> String {
    let mut out = Vec::new();
    write_inline(&mut out, announcements, theme, width).expect("written");
    String::from_utf8(out).expect("utf-8")
}

fn one(heading: &str, message: &str, theme: &Theme) -> String {
    written(&[Announcement { heading, message }], theme, None)
}

fn theme(profile: Profile) -> Theme {
    Theme::resolve(&Palette::default(), profile)
}

/// Every `ESC [ ... m` in `text`, each as its parameters.
fn sgr_codes(text: &str) -> Vec<String> {
    text.split('\x1b')
        .skip(1)
        .filter_map(|rest| rest.strip_prefix('['))
        .filter_map(|rest| rest.split_once('m').map(|(params, _)| params.to_string()))
        .collect()
}

#[test]
fn plain_is_the_heading_then_the_markdown_as_text() {
    let shown = one(
        "Saltbox Announcement - January 15, 2026",
        MESSAGE,
        &Theme::plain(),
    );
    assert_eq!(
        shown,
        "# Saltbox Announcement - January 15, 2026\n\n\
         ## Feature Update\n\n\
         A bold move, with code.\n\n\
         - one\n- two\n\n\
         ```yaml\nsettings:\n  enabled: true\n```\n"
    );
}

#[test]
fn announcements_follow_one_another_after_a_blank_line() {
    let shown = written(
        &[
            Announcement {
                heading: "first",
                message: "one",
            },
            Announcement {
                heading: "second",
                message: "two",
            },
        ],
        &Theme::plain(),
        None,
    );
    assert_eq!(shown, "# first\n\none\n\n# second\n\ntwo\n");
}

#[test]
fn nothing_of_the_files_escapes_or_controls_reaches_the_output() {
    let message = "\x1b]0;title\x07hi \x1b[31mred\x1b[0m\x07 \u{9b}2Jthere";
    for theme in [Theme::plain(), theme(Profile::TrueColor)] {
        let shown = one("date\x1b[2J\nnext", message, &theme);
        assert!(!shown.contains("title"), "{shown:?}");
        assert!(
            !shown.contains('\x07') && !shown.contains('\u{9b}'),
            "{shown:?}"
        );
        assert!(shown.contains("hi red there"), "{shown:?}");
        assert!(shown.contains("date next"), "{shown:?}");
        // Only the sheet's own colour codes: none of the file's.
        assert!(
            sgr_codes(&shown)
                .iter()
                .all(|code| code != "31" && code != "2J"),
            "{shown:?}"
        );
    }
}

/// Markdown's character references decode to any code point but 0
/// (pulldown-cmark), in text, link destinations and table cells: what
/// they decode to is sanitized as the file's own bytes are.
#[test]
fn character_references_bring_no_escape_or_control_back() {
    let message = "a &#27;[2J b &#x1b;]0;t&#7; c &#155;31m d &#x9b;H e &#13;f\n\n\
                   [link](&#27;]52;c;eA==&#7;)\n\n| x |\n|---|\n| &#27;[H&#8;y |\n";
    for theme in [Theme::plain(), theme(Profile::TrueColor)] {
        let shown = one("h", message, &theme);
        let sheet_codes: String = sgr_codes(&shown).concat();
        let without_sgr: String = shown
            .split('\x1b')
            .enumerate()
            .map(|(i, piece)| {
                if i == 0 {
                    piece
                } else {
                    // Every ESC left must start one of the sheet's SGRs.
                    let (params, rest) = piece
                        .strip_prefix('[')
                        .and_then(|p| p.split_once('m'))
                        .unwrap_or_else(|| panic!("a stray ESC: {shown:?}"));
                    assert!(
                        params.chars().all(|c| c.is_ascii_digit() || c == ';'),
                        "{shown:?}"
                    );
                    rest
                }
            })
            .collect();
        for control in ['\x07', '\x08', '\r', '\u{9b}'] {
            assert!(!without_sgr.contains(control), "{control:?} in {shown:?}");
        }
        assert!(!sheet_codes.contains("2J") && !sheet_codes.contains("52"));
        assert!(
            without_sgr.contains("a ") && without_sgr.contains('y'),
            "{without_sgr:?}"
        );
    }
}

/// Tabs reach the Markdown parser as tabs: `DisplayText` would expand
/// them to 8-column stops, and Markdown counts tab stops at 4, so a
/// tab-indented sub-list became one paragraph (the code review of
/// M74).
#[test]
fn tabs_keep_their_markdown_meaning() {
    let shown = one("h", "- item\n\t- sub\n\n-\ttabbed item\n", &Theme::plain());
    let spaces = one("h", "- item\n    - sub\n\n- tabbed item\n", &Theme::plain());
    assert_eq!(shown, spaces);
    assert!(shown.contains("- item\n    - sub\n"), "{shown:?}");
}

/// Lines and tabs come through as they were, every piece between them
/// sanitized.
#[test]
fn sanitizing_keeps_lines_and_tabs() {
    assert_eq!(sanitized("a\n\tb\x07\tc\n"), "a\n\tb\tc\n");
    assert_eq!(sanitized("\x1b[31mx\x1b[0m"), "x");
}

#[test]
fn plain_writes_no_escape_code() {
    let shown = one("heading", MESSAGE, &Theme::plain());
    assert!(!shown.contains('\x1b'), "{shown:?}");
}

#[test]
fn colour_hides_the_markers_and_styles_the_heading() {
    let theme = theme(Profile::TrueColor);
    let shown = one("Saltbox Announcement - January 15, 2026", MESSAGE, &theme);
    assert!(!shown.contains("## "), "{shown:?}");
    assert!(!shown.contains("```"), "{shown:?}");
    let heading = Sheet(theme.clone()).heading(1);
    let style = stream::ansi(heading);
    assert!(
        shown.starts_with(&format!(
            "{}{}{}\n\n",
            style.render(),
            " Saltbox Announcement - January 15, 2026 ",
            style.render_reset()
        )),
        "{shown:?}"
    );
    let plain_text: String = shown
        .split('\x1b')
        .map(|piece| piece.split_once('m').map_or(piece, |(_, rest)| rest))
        .collect();
    // No marker or fence of any kind takes a line or a line's start.
    assert_eq!(
        plain_text,
        " Saltbox Announcement - January 15, 2026 \n\nFeature Update\n\n\
         A bold move, with code.\n\n- one\n- two\n\nsettings:\n  enabled: true\n"
    );
}

#[test]
fn every_colour_fits_the_profile_the_highlighted_code_too() {
    for (profile, rgb, xterm) in [
        (Profile::TrueColor, true, false),
        (Profile::Ansi256, false, true),
        (Profile::Ansi, false, false),
    ] {
        let shown = one("heading", MESSAGE, &theme(profile));
        let codes = sgr_codes(&shown);
        assert!(!codes.is_empty(), "{profile:?}");
        let has = |marker: &str| codes.iter().any(|c| c.contains(marker));
        assert_eq!(has("38;2;") || has("48;2;"), rgb, "{profile:?}: {codes:?}");
        assert_eq!(
            has("38;5;") || has("48;5;"),
            xterm,
            "{profile:?}: {codes:?}"
        );
    }
}

#[test]
fn a_table_fits_the_width_given() {
    let message = "| Setting | Meaning |\n|---|---|\n| enabled | a long cell that has to wrap |\n";
    let shown = written(
        &[Announcement {
            heading: "h",
            message,
        }],
        &Theme::plain(),
        Some(24),
    );
    let width = |line: &str| Line::raw(line.to_string()).width();
    let widest = shown.lines().map(width).max().unwrap_or_default();
    assert!(widest <= 24, "{shown}");
    let natural = one("h", message, &Theme::plain());
    assert!(natural.lines().any(|line| width(line) > 24), "{natural}");
}

#[test]
fn every_role_of_the_sheet_is_the_palettes() {
    let theme = theme(Profile::TrueColor);
    let sheet = Sheet(theme.clone());
    let fg = |role| Style::from(theme.style(role)).fg;
    assert_eq!(sheet.heading(1).fg, fg(Role::OnAccent));
    assert_eq!(
        sheet.heading(1).bg,
        theme.color(Role::Accent).map(Into::into)
    );
    assert_eq!(sheet.heading(2).fg, fg(Role::Accent));
    assert_eq!(sheet.heading(3).fg, fg(Role::Text));
    assert_eq!(sheet.heading(4).fg, fg(Role::Muted));
    assert_eq!(sheet.code().fg, fg(Role::Code));
    assert_eq!(sheet.code().bg, theme.color(Role::CodeBg).map(Into::into));
    assert_eq!(sheet.link().fg, fg(Role::Link));
    assert_eq!(sheet.blockquote().fg, fg(Role::Muted));
    assert_eq!(sheet.heading_meta().fg, fg(Role::Faint));
    assert_eq!(sheet.metadata_block().fg, fg(Role::Muted));
    assert_eq!(sheet.html().fg, fg(Role::Muted));
    assert_eq!(sheet.math_inline(), sheet.code());
    assert_eq!(sheet.math_display(), sheet.code());
    assert_eq!(sheet.footnote_ref().fg, fg(Role::Link));
    assert_eq!(sheet.footnote_def().fg, fg(Role::Muted));
    assert_eq!(sheet.definition_term().fg, fg(Role::Text));
    assert_eq!(sheet.definition_description().fg, fg(Role::Text));
    assert_eq!(sheet.alert(AlertKind::Note).fg, fg(Role::Accent));
    assert_eq!(sheet.alert(AlertKind::Tip).fg, fg(Role::Ok));
    assert_eq!(sheet.alert(AlertKind::Important).fg, fg(Role::Accent2));
    assert_eq!(sheet.alert(AlertKind::Warning).fg, fg(Role::Warn));
    assert_eq!(sheet.alert(AlertKind::Caution).fg, fg(Role::Problem));
    assert_eq!(sheet.table_header().fg, fg(Role::Accent));
    assert_eq!(sheet.table_cell().fg, fg(Role::Text));
    assert_eq!(sheet.table_border().fg, fg(Role::Border));
    assert_eq!(sheet.list_marker().fg, fg(Role::Accent));
    assert_eq!(sheet.image_alt().fg, fg(Role::Muted));
    for style in [
        sheet.heading(1),
        sheet.heading(2),
        sheet.heading(3),
        sheet.definition_term(),
        sheet.table_header(),
        sheet.list_marker(),
    ] {
        assert!(style.add_modifier.contains(Modifier::BOLD), "{style:?}");
    }
    for style in [sheet.heading(4), sheet.blockquote(), sheet.image_alt()] {
        assert!(style.add_modifier.contains(Modifier::ITALIC), "{style:?}");
    }
    assert!(sheet.link().add_modifier.contains(Modifier::UNDERLINED));
}

/// HTML, a block (one problem for its lines) and inline, and an
/// undefined reference link are problems, in the message's order;
/// HTML in code, a defined reference, a plain link and autolinks
/// aren't.
#[test]
fn the_markdown_problems() {
    assert_eq!(
        problems(
            "Text <b>bold</b> and [docs][guide].\n\n<div>\nraw\n</div>\n\nAlso [missing][], not [beta]."
        ),
        vec![
            Problem::Html("<b>".to_owned()),
            Problem::Html("</b>".to_owned()),
            Problem::UndefinedLink("guide".to_owned()),
            Problem::Html("<div>".to_owned()),
            Problem::UndefinedLink("missing".to_owned()),
        ]
    );
    assert_eq!(
        problems(
            "`<b>` in code, [defined][d], [plain](https://example.com), \
             <https://example.com>.\n\n```html\n<div></div>\n```\n\n[d]: https://example.com\n"
        ),
        Vec::<Problem>::new()
    );
    assert_eq!(
        Problem::Html("<b>".to_owned()).to_string(),
        "`message` has HTML, which sb shows as text: '<b>'"
    );
    assert_eq!(
        Problem::UndefinedLink("guide".to_owned()).to_string(),
        "`message` links to '[guide]', which it doesn't define"
    );
    let long = format!("<p class=\"{}\">", "x".repeat(60));
    let Some(Problem::Html(shown)) = problems(&long).into_iter().next() else {
        panic!("no problem for {long}");
    };
    assert_eq!(shown.chars().count(), 41, "{shown}");
    assert!(shown.ends_with('…'), "{shown}");
}

#[test]
fn sanitized_borrows_clean_ascii_and_cleans_controls() {
    assert!(matches!(
        sanitized("plain\n\tindented\n"),
        Cow::Borrowed("plain\n\tindented\n")
    ));
    assert_eq!(
        sanitized("a\x1b[31mred\x1b[0m\n\tb\x7fc\r\nd").as_ref(),
        "ared\n\tbc\nd"
    );
    assert_eq!(sanitized("café ✓\n").as_ref(), "café ✓\n");
    assert!(matches!(safe("plain text"), Cow::Borrowed("plain text")));
    assert!(matches!(safe("café ✓"), Cow::Borrowed("café ✓")));
    assert_eq!(safe("a\tb").as_ref(), "a       b");
}
