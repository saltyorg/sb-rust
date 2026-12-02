//! The key hints every screen shares (tui spec, "Keys: one map for every
//! screen", Hints and The `?` overlay): each screen's keys as one table
//! ([`Keys`]), the footer row fitted to the width ([`footer`]), and the
//! `?` overlay listing every key of the screen ([`Overlay`]).
//!
//! - **The footer** is a `Line` of `Span`s, as every screen drew its hints
//!   before. Its fit is ours (domain logic; ratatui, tui-widgets and
//!   ratatui's third-party widgets have no key-hint widget): the screen's
//!   hints left-aligned in its order of importance, the last ones dropped
//!   whole when the row is too narrow, and a tail (`? keys · q quit`)
//!   right-aligned and never dropped. sb-go's hint row (bubbles `help`'s
//!   `ShortHelpView`) also dropped whole items from the end
//!   (<https://github.com/charmbracelet/bubbles/blob/v2.2.1/help/help.go>,
//!   `shouldAddItem`). Widths are display widths (`Span::width`).
//! - **The overlay** is ratatui's popup pattern: `Clear`, then a bordered
//!   `Block` over a centred `Rect`
//!   (<https://ratatui.rs/examples/apps/popup/>,
//!   <https://docs.rs/ratatui-core/0.1.2/ratatui_core/layout/struct.Rect.html#method.centered>),
//!   for the block's bottom title, which tui-popup's `Popup` has no field
//!   for. Its groups go in two columns when one column is taller than the
//!   screen and two fit; otherwise one column, scrolled in a tui-scrollview
//!   `ScrollView` ([`crate::split::render_scrolled`]) when taller than the
//!   screen. Any key that doesn't scroll it closes it and does nothing
//!   else, so `q` closes it without quitting.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use sb_cli_core::theme::{Role, Theme};
use tui_scrollview::ScrollViewState;

use crate::term::Flow;

/// One footer hint: its keys as shown, and what they do.
pub(crate) type Hint = (&'static str, &'static str);

/// What a key means (tui spec, "Keys: one map for every screen", rule 1):
/// a key has the same meaning on every screen it works on. `Direction`
/// is rule 7's one declared class: ← → and `h` `l` point at what the
/// screen holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Meaning {
    Move,
    Page,
    Ends,
    Direction,
    Open,
    Part,
    Find,
    Back,
    Leave,
    Stop,
    Help,
    Save,
    Edit,
    Add,
    Delete,
    Undo,
    Menu,
    NewLine,
    Follow,
    Wrap,
    Time,
}

/// One row of a screen's key table: its keys, each as the overlay shows
/// it, what they do there, and what they mean everywhere.
#[derive(Debug)]
pub(crate) struct Key {
    pub(crate) keys: &'static [&'static str],
    pub(crate) what: &'static str,
    pub(crate) meaning: Meaning,
}

/// A heading of the overlay and its rows.
#[derive(Debug)]
pub(crate) struct Group {
    pub(crate) title: &'static str,
    pub(crate) keys: &'static [Key],
}

/// A screen's keys: its name in the overlay's title, its groups, a line
/// on the mouse, and the lines under it.
#[derive(Debug)]
pub(crate) struct Keys {
    pub(crate) screen: &'static str,
    pub(crate) groups: &'static [Group],
    pub(crate) mouse: &'static str,
    /// Lines under the mouse's, each a label and its text, laid out as
    /// the mouse's line (the fact editor's `Copy a value:`).
    pub(crate) notes: &'static [(&'static str, &'static str)],
}

impl Keys {
    /// The key that opens the overlay, as the footer's tail names it: `?`,
    /// or F1 where the table has no `?` (a form, whose fields take it).
    pub(crate) fn help_key(&self) -> &'static str {
        self.groups
            .iter()
            .flat_map(|g| g.keys)
            .find(|k| k.meaning == Meaning::Help)
            .and_then(|k| k.keys.first().copied())
            .unwrap_or("?")
    }
}

/// The separator between hints, and the least room before the tail.
const SEPARATOR: &str = " · ";
const BEFORE_TAIL: usize = 3;

fn width(text: &str) -> usize {
    Span::raw(text).width()
}

fn hint_width(&(keys, what): &Hint) -> usize {
    width(keys) + 1 + width(what)
}

fn hints_width(hints: &[Hint]) -> usize {
    hints.iter().map(hint_width).sum::<usize>() + width(SEPARATOR) * hints.len().saturating_sub(1)
}

/// `hints` as spans: each key in the accent, its words muted, a faint
/// separator between them.
fn spans(theme: &Theme, hints: &[Hint]) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, (keys, what)) in hints.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(
                SEPARATOR,
                Style::from(theme.style(Role::Faint)),
            ));
        }
        spans.push(Span::styled(*keys, Style::from(theme.style(Role::Accent))));
        spans.push(Span::styled(
            format!(" {what}"),
            Style::from(theme.style(Role::Muted)),
        ));
    }
    spans
}

/// The footer row, `width` columns wide: as many of `hints` as fit, in
/// order, whole, then `tail` right-aligned. When even the tail doesn't
/// fit, its first hint alone (`? keys`).
pub(crate) fn footer(theme: &Theme, hints: &[Hint], tail: &[Hint], width: u16) -> Line<'static> {
    let width = usize::from(width);
    let tail = if hints_width(tail) <= width {
        tail
    } else {
        &tail[..tail.len().min(1)]
    };
    let tail_width = hints_width(tail);
    let mut shown = 0;
    while shown < hints.len() && hints_width(&hints[..=shown]) + BEFORE_TAIL + tail_width <= width {
        shown += 1;
    }
    let mut left = spans(theme, &hints[..shown]);
    let used = hints_width(&hints[..shown]);
    let pad = width.saturating_sub(used + tail_width);
    left.push(Span::raw(" ".repeat(pad)));
    left.extend(spans(theme, tail));
    Line::from(left)
}

/// [`footer`] after `lead` (the log picker's trouble text, in `style`),
/// which leads the row and is never dropped (tui spec, "Hints": trouble
/// and notices keep their places): three spaces after it, then the
/// hints that still fit. Cut with `…` only when it alone is wider than
/// the room the tail leaves.
pub(crate) fn footer_led(
    theme: &Theme,
    lead: Option<(&str, Style)>,
    hints: &[Hint],
    tail: &[Hint],
    columns: u16,
) -> Line<'static> {
    let Some((lead, style)) = lead else {
        return footer(theme, hints, tail, columns);
    };
    let room = usize::from(columns).saturating_sub(hints_width(tail) + BEFORE_TAIL);
    // Too narrow for any of it beside the tail: the tail alone.
    if room == 0 {
        return footer(theme, hints, tail, columns);
    }
    // Cut to the room, `…` in its last column (term-ui's `fit`, console's
    // `truncate_str`).
    let lead = sb_term_ui::fit(lead, room);
    let used = u16::try_from(width(&lead) + BEFORE_TAIL).unwrap_or(u16::MAX);
    let rest = footer(theme, hints, tail, columns.saturating_sub(used));
    let mut spans = vec![
        Span::styled(lead, style),
        Span::raw(" ".repeat(BEFORE_TAIL)),
    ];
    spans.extend(rest.spans);
    Line::from(spans)
}

/// The `?` overlay's state: whether it is open, its scroll, and its area
/// in the last frame (for a click outside it).
#[derive(Debug, Default)]
pub(crate) struct Overlay {
    open: bool,
    scroll: ScrollViewState,
    area: Rect,
    /// Whether the last frame scrolled it: drawn whole, the scroll keys
    /// close it as any key does.
    scrolling: bool,
}

/// Whether `key` is one of the keys that scroll the overlay while it is
/// taller than the screen.
fn scrolls(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Char('k' | 'j' | 'b' | ' ' | 'g' | 'G')
    )
}

impl Overlay {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Whether `key` opens the overlay: `?` (plain, or with Shift as
    /// terminals send it) unless a text box takes it (`typing`), F1
    /// always (htop's help key, for text boxes).
    pub(crate) fn opens(key: &KeyEvent, typing: bool) -> bool {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::F(1) => true,
            KeyCode::Char('?') => plain && !typing,
            _ => false,
        }
    }

    pub(crate) fn open(&mut self) {
        self.open = true;
        self.scroll = ScrollViewState::default();
    }

    /// A key while open: the scroll keys scroll it while it scrolls; any
    /// other key closes it and does nothing else.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Flow {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if plain && self.scrolling && scrolls(key.code) {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.scroll.scroll_up(),
                KeyCode::Down | KeyCode::Char('j') => self.scroll.scroll_down(),
                KeyCode::PageUp | KeyCode::Char('b') => self.scroll.scroll_page_up(),
                KeyCode::PageDown | KeyCode::Char(' ') => self.scroll.scroll_page_down(),
                KeyCode::Home | KeyCode::Char('g') => self.scroll.scroll_to_top(),
                _ => self.scroll.scroll_to_bottom(),
            }
        } else {
            self.open = false;
        }
        Flow::Redraw
    }

    /// The mouse while open: the wheel scrolls; a click outside closes.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent) -> Flow {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.scroll.scroll_down(),
            MouseEventKind::ScrollUp => self.scroll.scroll_up(),
            MouseEventKind::Down(MouseButton::Left)
                if !self.area.contains(Position::new(mouse.column, mouse.row)) =>
            {
                self.open = false;
            }
            _ => return Flow::Unchanged,
        }
        Flow::Redraw
    }

    /// The overlay over the screen, when open.
    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, keys: &Keys, theme: &Theme) {
        if !self.open {
            return;
        }
        let screen = frame.area();
        let room = screen.inner(Margin::new(1, 1));
        let style = |role| Style::from(theme.style(role));
        // One column, its descriptions, the mouse's line and the notes
        // wrapped to `text` columns with each continuation under its own
        // column (none: as long as they are).
        let one_column = |text: Option<usize>| {
            let mut lines = column(keys.groups, theme, text);
            lines.push(Line::raw(""));
            lines.extend(last_lines(keys, theme, text));
            lines
        };
        // In two columns the mouse's line and the notes go one row each
        // under both.
        let last = last_lines(keys, theme, None);
        let unwrapped = one_column(None);
        let two = (rows(unwrapped.len()) > room.height)
            .then(|| two_columns(keys, theme, room))
            .flatten();
        let content_width = match &two {
            // As wide as the mouse's line and the notes too, which go
            // under both columns unwrapped.
            Some((left, right)) => {
                (line_width(left) + 3 + line_width(right)).max(line_width(&last))
            }
            None => line_width(&unwrapped),
        };
        let width = u16::try_from(content_width + 3)
            .unwrap_or(u16::MAX)
            .max(u16::try_from(width(keys.screen) + 12).unwrap_or(u16::MAX))
            .min(room.width);
        // One column is wrapped to the box, a column narrower when its
        // scrollbar takes one, each continuation hung under its column
        // ([`column`]); what still overflows (a key wider than a tiny box)
        // wraps in the `Paragraph`, its rows counted by
        // `Paragraph::line_count` (ratatui's `unstable-rendered-line-info`,
        // ADR-001).
        let wrapped = |lines: &[Line<'static>], width: u16| {
            Paragraph::new(lines.to_vec())
                .wrap(Wrap { trim: false })
                .line_count(width)
        };
        let inside = width.saturating_sub(2);
        let mut one = match two {
            Some(_) => Vec::new(),
            None => one_column(Some(usize::from(inside))),
        };
        let content_rows = match &two {
            Some((left, right)) => left.len().max(right.len()) + 1 + last.len(),
            None => wrapped(&one, inside),
        };
        let fits = rows(content_rows) <= room.height;
        if two.is_none() && !fits {
            one = one_column(Some(usize::from(inside.saturating_sub(1))));
        }
        self.scrolling = !fits;
        let height = rows(content_rows).min(room.height);
        let area = screen.centered(Constraint::Length(width), Constraint::Length(height));
        self.area = area;
        let closes = if fits {
            " any key closes "
        } else {
            " ↑↓ scroll · other keys close "
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style(Role::Border))
            .title(Span::styled(
                format!(" Keys: {} ", keys.screen),
                style(Role::Accent).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Span::styled(closes, style(Role::Muted)))
            .style(style(Role::Text));
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        match two {
            Some((left, right)) => draw_two_columns(frame, inner, left, right, last),
            None if fits => {
                frame.render_widget(Paragraph::new(one).wrap(Wrap { trim: false }), inner);
            }
            None => {
                let width = inner.width.saturating_sub(1);
                let size = Size::new(
                    width,
                    u16::try_from(wrapped(&one, width)).unwrap_or(u16::MAX),
                );
                crate::split::render_scrolled(
                    frame,
                    inner,
                    &mut self.scroll,
                    Paragraph::new(one).wrap(Wrap { trim: false }),
                    size,
                );
            }
        }
    }
}

/// The overlay's inside in two columns: the columns, a blank row, then
/// the mouse's line and the notes (`last`), a row each.
fn draw_two_columns(
    frame: &mut Frame<'_>,
    inner: Rect,
    left: Vec<Line<'static>>,
    right: Vec<Line<'static>>,
    last: Vec<Line<'static>>,
) {
    let [columns, _, last_rows] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(u16::try_from(last.len()).unwrap_or(u16::MAX)),
    ])
    .areas(inner);
    let [left_area, right_area] = Layout::horizontal([
        Constraint::Length(u16::try_from(line_width(&left)).unwrap_or(u16::MAX)),
        Constraint::Fill(1),
    ])
    .spacing(3)
    .areas(columns);
    frame.render_widget(Paragraph::new(left), left_area);
    frame.render_widget(Paragraph::new(right), right_area);
    frame.render_widget(Paragraph::new(last), last_rows);
}

/// A box of `n` lines' rows with its borders.
fn rows(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX).saturating_add(2)
}

fn line_width(lines: &[Line<'_>]) -> usize {
    lines.iter().map(Line::width).max().unwrap_or(0)
}

/// The least room a wrapped description keeps: narrower, it is left to
/// the `Paragraph`'s own wrap. Below 8 columns a hanging column holds a
/// ragged word or less a row, taller than the paragraph's wrap from the
/// box's edge, which then reads better.
const LEAST_DESCRIPTION: usize = 8;

/// The mouse's line's label.
const MOUSE_LABEL: &str = "Mouse";

/// `text` wrapped at words to `room` columns, its pieces trimmed at the
/// breaks, for a continuation hung under its column. Why not the
/// `Paragraph`'s `Wrap`: it has only `trim`, no hanging indent
/// (<https://docs.rs/ratatui/0.30.2/ratatui/widgets/struct.Wrap.html>),
/// so a continuation starts at the box's edge; ratatui's `Table` cells
/// don't wrap, and textwrap's `subsequent_indent` isn't a dependency.
/// The breaks are term-ui's `wrap_line` (tabled's `Wrap::wrap`, display
/// widths as the footer's `Span::width` measures them: both are
/// unicode-width's), a word wider than `room` broken anywhere. Whole when
/// it fits, or when `room` is under [`LEAST_DESCRIPTION`].
fn pieces(text: &str, room: usize) -> Vec<String> {
    if room < LEAST_DESCRIPTION || width(text) <= room {
        return vec![text.to_owned()];
    }
    sb_term_ui::wrap_line(text, room, true)
}

/// A labelled line, ` <label>: <text>` (the mouse's, ` Mouse: <how>`),
/// its text wrapped to `room` columns with each continuation under it
/// (none: one line).
fn labelled_lines(
    label: &str,
    text: &str,
    theme: &Theme,
    room: Option<usize>,
) -> Vec<Line<'static>> {
    let style = Style::from(theme.style(Role::Muted));
    let label = format!(" {label}: ");
    let room = room.map_or(usize::MAX, |room| room.saturating_sub(width(&label)));
    pieces(text, room)
        .into_iter()
        .enumerate()
        .map(|(i, piece)| {
            let lead = if i == 0 {
                label.clone()
            } else {
                " ".repeat(width(&label))
            };
            Line::styled(format!("{lead}{piece}"), style)
        })
        .collect()
}

/// The lines under the groups: the mouse's, then each note's, wrapped to
/// `room` columns (none: one line each).
fn last_lines(keys: &Keys, theme: &Theme, room: Option<usize>) -> Vec<Line<'static>> {
    let mut lines = labelled_lines(MOUSE_LABEL, keys.mouse, theme, room);
    for (label, text) in keys.notes {
        lines.extend(labelled_lines(label, text, theme, room));
    }
    lines
}

/// `groups` as the overlay's lines: each heading, then its keys, as wide
/// as the column's widest, then what they do, wrapped to `text` columns
/// with each continuation under the description column (none: as long as
/// they are).
fn column(groups: &[Group], theme: &Theme, text: Option<usize>) -> Vec<Line<'static>> {
    let style = |role| Style::from(theme.style(role));
    let keys_width = groups
        .iter()
        .flat_map(|g| g.keys)
        .map(|k| width(&k.keys.join(" ")))
        .max()
        .unwrap_or(0);
    // The description column: two spaces, the keys, two spaces.
    let at = 2 + keys_width + 2;
    let room = text.map_or(usize::MAX, |text| text.saturating_sub(at));
    let mut lines = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        if i > 0 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::styled(
            format!(" {}", group.title),
            style(Role::Accent).add_modifier(Modifier::BOLD),
        ));
        for key in group.keys {
            let shown = key.keys.join(" ");
            let pad = keys_width - width(&shown);
            let mut what = pieces(key.what, room).into_iter();
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(shown, style(Role::Accent)),
                Span::raw(" ".repeat(pad + 2)),
                Span::styled(what.next().unwrap_or_default(), style(Role::Text)),
            ]));
            for piece in what {
                lines.push(Line::from(vec![
                    Span::raw(" ".repeat(at)),
                    Span::styled(piece, style(Role::Text)),
                ]));
            }
        }
    }
    lines
}

/// The groups in two columns, when two fit in `room` with the mouse's
/// line and the notes under them: the split that makes the taller column
/// shortest.
fn two_columns(
    keys: &Keys,
    theme: &Theme,
    room: Rect,
) -> Option<(Vec<Line<'static>>, Vec<Line<'static>>)> {
    (1..keys.groups.len())
        .map(|at| {
            (
                column(&keys.groups[..at], theme, None),
                column(&keys.groups[at..], theme, None),
            )
        })
        .min_by_key(|(left, right)| left.len().max(right.len()))
        .filter(|(left, right)| {
            line_width(left) + 3 + line_width(right) + 3 <= usize::from(room.width)
                && rows(left.len().max(right.len()) + 1 + last_lines(keys, theme, None).len())
                    <= room.height
        })
}

/// The key event a table's key name stands for, for the screens' tests
/// that press every key of their table; none for Ctrl+C, which the event
/// loop takes before any screen.
#[cfg(test)]
pub(crate) fn event(name: &str) -> Option<KeyEvent> {
    let plain = |code| Some(KeyEvent::new(code, KeyModifiers::NONE));
    match name {
        "↑" => plain(KeyCode::Up),
        "↓" => plain(KeyCode::Down),
        "←" => plain(KeyCode::Left),
        "→" => plain(KeyCode::Right),
        "PgUp" => plain(KeyCode::PageUp),
        "PgDn" => plain(KeyCode::PageDown),
        "Home" => plain(KeyCode::Home),
        "End" => plain(KeyCode::End),
        "Enter" => plain(KeyCode::Enter),
        "Esc" => plain(KeyCode::Esc),
        "Tab" => plain(KeyCode::Tab),
        "Shift-Tab" => Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
        "Space" => plain(KeyCode::Char(' ')),
        "Menu" => plain(KeyCode::Menu),
        "F1" => plain(KeyCode::F(1)),
        "Ctrl+C" => None,
        "Ctrl+S" => Some(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
        "Alt+Enter" => Some(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
        one if one.chars().count() == 1 => plain(KeyCode::Char(one.chars().next()?)),
        other => panic!("no key event for {other:?}"),
    }
}

/// Every key of `keys`' groups whose titles `only` admits, as events, with
/// its name.
#[cfg(test)]
pub(crate) fn events(keys: &Keys, only: impl Fn(&str) -> bool) -> Vec<(&'static str, KeyEvent)> {
    keys.groups
        .iter()
        .filter(|g| only(g.title))
        .flat_map(|g| g.keys)
        .flat_map(|k| k.keys.iter())
        .filter_map(|name| event(name).map(|e| (*name, e)))
        .collect()
}

#[cfg(test)]
mod tests;
