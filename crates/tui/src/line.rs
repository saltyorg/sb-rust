//! A log line as screen text (tui spec, "Lines" and "Text path"):
//! `2026-11-13T10:04:05+0100 <origin>: <message>`, local time to the
//! second (journalctl's `short-iso` without the host name), the message
//! cut at the record cap with a Muted notice, sanitized by term-ui's
//! `DisplayText`, then turned into spans by ansi-to-tui.
//!
//! - ansi-to-tui's `IntoText`
//!   (<https://docs.rs/ansi-to-tui/9.0.0/ansi_to_tui/trait.IntoText.html>)
//!   parses the SGR `DisplayText` keeps; nothing else reaches it. A code
//!   that turns a colour or modifier off leaves it unset, so the text
//!   after it takes the style beneath: none, as the viewer draws the
//!   log's text with no style of its own
//!   (<https://docs.rs/ansi-to-tui/9.0.0/ansi_to_tui/#resets-and-base-styles>).
//! - Under `ansi256` and `ansi` a log span's colours go through
//!   anstyle-lossy (`color_to_xterm`, `color_to_ansi`,
//!   <https://docs.rs/anstyle-lossy/1.1.5/anstyle_lossy/>) as the palette's
//!   do (ADR-002 decisions 3 and 5), through ratatui-core's `anstyle`
//!   conversions; under `ascii` the text is built with colour off.
//! - Local time is `/etc/localtime` through jiff's `TimeZone::tzif`
//!   (<https://docs.rs/jiff/1.1.1/jiff/tz/struct.TimeZone.html#method.tzif>;
//!   the tui spec's "Lines", as config decision 7 reads zones), else UTC.
//!   Why not `TimeZone::try_system`: it needs jiff's `tz-system` feature
//!   (and `tzdb-zoneinfo` for a named `TZ`), off workspace-wide; the spec
//!   names `/etc/localtime`, so `TZ` isn't read (journalctl's is).

use std::fmt::Write as _;

use ansi_to_tui::IntoText as _;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line as TextLine, Span, Text};
use sb_cli_core::theme::{Profile, Role, Theme};
use sb_term_ui::DisplayText;

use crate::search;
use crate::source::Line;

/// The record cap: a message's bytes past it aren't shown (tui decision
/// 12).
pub const RECORD_CAP: usize = 64 << 10;

/// The most of an origin shown (and held, [`Line::new`]): a service sets
/// its own identifier, so it is untrusted and unbounded too.
pub const ORIGIN_CAP: usize = 256;

/// The local time zone: `/etc/localtime`'s `TZif` data, else UTC.
#[must_use]
pub fn local_zone() -> TimeZone {
    zone_from(std::fs::read("/etc/localtime").ok().as_deref())
}

/// `data` as a `TZif` zone, or UTC without one or when it doesn't parse.
fn zone_from(data: Option<&[u8]>) -> TimeZone {
    data.and_then(|data| TimeZone::tzif("localtime", data).ok())
        .unwrap_or(TimeZone::UTC)
}

/// How lines are drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    /// Time and origin shown (`t`).
    pub meta: bool,
    pub zone: TimeZone,
    /// The run's theme: its profile decides the log spans' colours, its
    /// Muted role the cut notice.
    pub theme: Theme,
    /// Bytes of a message shown ([`RECORD_CAP`]; smaller in tests).
    pub record_cap: usize,
}

impl Format {
    /// The viewer's default: time and origin shown, the record cap.
    #[must_use]
    pub fn new(zone: TimeZone, theme: Theme) -> Self {
        Self {
            meta: true,
            zone,
            theme,
            record_cap: RECORD_CAP,
        }
    }

    pub(crate) fn style(&self, role: Role) -> Style {
        Style::from(self.theme.style(role))
    }

    /// `role`'s colour as a background, none under `ascii`.
    pub(crate) fn bg(&self, role: Role) -> Style {
        Style::from(anstyle::Style::new().bg_color(self.theme.color(role)))
    }

    /// How a search match is lit (the maintainer, 2026-11-14; tui
    /// decision 23): the `SearchHit` background under truecolor and
    /// ansi256, reverse video under ansi and ascii. The 16-colour pick,
    /// yellow, hid a yellow span inside a match, and ascii has no colour;
    /// ratatui's `Modifier::REVERSED`
    /// (<https://docs.rs/ratatui/0.30.2/ratatui/style/struct.Modifier.html>)
    /// is patched over each span's own colours.
    pub(crate) fn hit(&self) -> Style {
        match self.theme.profile() {
            Profile::TrueColor | Profile::Ansi256 => self.bg(Role::SearchHit),
            Profile::Ansi | Profile::Ascii => Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    pub(crate) fn colour(&self) -> bool {
        self.theme.profile() != Profile::Ascii
    }
}

/// `line` as screen text: one screen line per line of the message, the
/// time and origin before the first, the cut notice after the last.
#[must_use]
pub fn text(line: &Line, format: &Format) -> Text<'static> {
    searched(line, format, "", Style::new())
}

/// The message's bytes shown: cut at the record cap, and how many went,
/// those its source didn't keep ([`Line::cut`]) too.
pub(crate) fn shown<'a>(line: &'a Line, format: &Format) -> (&'a [u8], usize) {
    // A byte cut: it can split a character (one U+FFFD before the notice)
    // or an SGR (dropped by `DisplayText`), both harmless.
    let cut = line.message.len().saturating_sub(format.record_cap);
    (&line.message[..line.message.len() - cut], cut + line.cut)
}

/// What search reads of `line` (tui spec, "Search"): the message's screen
/// lines as the screen shows them with colour off (`DisplayText`, research
/// decision 10), cut at the record cap. The time and origin aren't
/// searched, as journalctl's `--grep` matches the message alone
/// (<https://www.freedesktop.org/software/systemd/man/latest/journalctl.html#-g>).
fn searchable(line: &Line, format: &Format) -> DisplayText {
    DisplayText::from_bytes(shown(line, format).0, false)
}

/// The matches of a compiled `query` in raw message `bytes` capped at
/// `record_cap` ([`search::Query::count`]), borrowing `bytes` directly via
/// [`DisplayText::plain_slice`] whenever no escape/control sanitization is
/// needed.
pub(crate) fn hits_bytes(bytes: &[u8], record_cap: usize, query: &search::Query) -> usize {
    if query.is_empty() {
        return 0;
    }
    let shown = &bytes[..bytes.len().min(record_cap)];
    if let Some(plain) = DisplayText::plain_slice(shown) {
        return plain.split('\n').map(|l| query.count(l)).sum();
    }
    DisplayText::from_bytes(shown, false)
        .lines()
        .map(|l| query.count(l))
        .sum()
}

/// The matches of `query` in `line`'s message ([`search::matches`]).
#[cfg(test)]
pub(crate) fn hits(line: &Line, format: &Format, query: &str) -> usize {
    hits_bytes(&line.message, format.record_cap, &search::Query::new(query))
}

/// Where the `nth` match of `query` in `line` starts on screen: the
/// screen line of the entry it is on, the text drawn before it on that
/// line (the time and origin too, on the first), and the rest of the word
/// it starts in (a word wrap moves a word whole).
pub(crate) fn hit_lead(
    line: &Line,
    format: &Format,
    query: &str,
    nth: usize,
) -> Option<(usize, String, String)> {
    let plain = searchable(line, format);
    let (row, text, at) = plain
        .lines()
        .enumerate()
        .flat_map(|(row, text)| {
            search::matches(text, query)
                .into_iter()
                .map(move |m| (row, text, m.start))
        })
        .nth(nth)?;
    let mut lead = if row == 0 && format.meta {
        meta(line, format)
    } else {
        String::new()
    };
    lead.push_str(&text[..at]);
    let word = text[at..]
        .split(char::is_whitespace)
        .next()
        .unwrap_or_default()
        .to_owned();
    Some((row, lead, word))
}

/// [`text`] with every match of `query` in the message patched with `hit`
/// ([`Format::hit`]); the time, origin and cut notice aren't searched.
pub(crate) fn searched(line: &Line, format: &Format, query: &str, hit: Style) -> Text<'static> {
    let (shown, cut) = shown(line, format);
    build(line, format, shown, cut, query, hit)
}

/// [`searched`] as a window with wrap off shows it: its first `rows`
/// screen lines, each right through column `columns` (the time and
/// origin counted), and maybe some of what follows; with whether that is
/// the whole message's text, so that no window needs it built again.
/// Only as much of the
/// message as that needs is built, the work of a frame with wrap off
/// (M73's follow-up: building every record in view whole, `DisplayText`
/// over 5,000+ bytes each, cost a frame of 70 of them 5 to 10 ms at
/// 240×70).
///
/// The text of a prefix of the message is that of the whole message up
/// to the prefix's end: `DisplayText` and ansi-to-tui read in order,
/// and the end can only split a character (one U+FFFD) or drop an
/// unfinished escape sequence. The exceptions are handled: a carriage
/// return with text after it, which takes back what came before it on
/// its line, on the line the prefix ends on or after it, means the
/// whole message is built ([`takes_back`]); a match that starts in the
/// window must be in the prefix whole, so the prefix reaches past
/// `columns` by twice the query's characters (at most two columns
/// each), and by two more for a character the end splits. The cut
/// notice is past the window and left out. The prefix starts at twice
/// the columns in bytes and doubles until it fills the window.
/// UNVERIFIED for ansi-to-tui, whose docs say nothing of a prefix: checked
/// by drawing both texts in `a_window_draws_within_as_the_whole_text`
/// (colour across the end, tabs, wide, combining and split characters,
/// carriage returns, searches).
pub(crate) fn within(
    line: &Line,
    format: &Format,
    query: &str,
    hit: Style,
    rows: usize,
    columns: usize,
) -> (Text<'static>, bool) {
    let (shown, cut) = shown(line, format);
    let rows = rows.max(1);
    let columns = columns + 2 * query.to_lowercase().chars().count() + 2;
    let mut end = columns.saturating_mul(2);
    loop {
        if end >= shown.len() || takes_back(shown, end) {
            return (build(line, format, shown, cut, query, hit), true);
        }
        let text = build(line, format, &shown[..end], 0, query, hit);
        let filled = match text.lines.len().cmp(&rows) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Equal => text.lines[rows - 1].width() >= columns,
            std::cmp::Ordering::Less => false,
        };
        if filled {
            return (text, false);
        }
        end = end.saturating_mul(2);
    }
}

/// Whether a carriage return on the line the prefix `..end` of `bytes`
/// ends on, or after it, is followed by something other than another
/// carriage return or a newline: `DisplayText` may then drop what came
/// before it on its line, which the prefix's text still shows. The scan
/// starts at that line's start, not at the prefix's end: a carriage
/// return stays pending across bytes that print nothing (a C1 code,
/// the rest of an escape sequence), so what takes its line back can
/// come after the end though the return came before it.
pub(crate) fn takes_back(bytes: &[u8], end: usize) -> bool {
    let from = bytes[..end]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |at| at + 1);
    bytes[from..]
        .windows(2)
        .any(|pair| pair[0] == b'\r' && !matches!(pair[1], b'\r' | b'\n'))
}

/// How many screen lines `line` takes with wrap off: [`text`]'s lines,
/// counted without building it. A newline ends a screen line, a final
/// one adds none, and an empty message is one line (`DisplayText`), so
/// the count is the newlines', from the bytes, unless a newline can be
/// inside a string sequence (OSC, DCS, SOS, PM, APC: `ESC` and `]`, `P`,
/// `X`, `^` or `_`), whose payload the DEC parser swallows newlines and
/// all, or the message holds a C1 code (UTF-8 `C2 80` to `C2 9F`), which
/// starts one or which `DisplayText` drops; then `DisplayText` counts
/// them. Everywhere else the parser executes a newline, in an escape or
/// control sequence too (<https://vt100.net/emu/dec_ansi_parser>, the
/// `execute` action of every state but the string ones; anstyle-parse
/// 1.0.0's table). Why not anstyle-parse's `Parser` with a `Perform`
/// that counts `execute(b'\n')`
/// (<https://docs.rs/anstyle-parse/1.0.0/anstyle_parse/trait.Perform.html>),
/// which follows the table itself: on a 5,000-byte record it took 17 µs
/// against the scan's 5 µs (release, by hand), about 1.2 ms against
/// 0.35 ms for the 70 records a switch to wrap off measures, and it
/// would make anstyle-parse a direct dependency of this crate; the
/// tests pin the scan to `DisplayText`'s count either way.
pub(crate) fn screen_lines(line: &Line, format: &Format) -> usize {
    let shown = shown(line, format).0;
    let hidden = shown.windows(2).any(|pair| {
        matches!(
            pair,
            [0x1b, b']' | b'P' | b'X' | b'^' | b'_'] | [0xc2, 0x80..=0x9f]
        )
    });
    if hidden {
        return searchable(line, format).lines().len();
    }
    shown.split(|&b| b == b'\n').count() - usize::from(shown.last() == Some(&b'\n'))
}

/// [`searched`] of `shown`, the message's bytes to show, with the cut
/// notice for `cut` bytes not shown.
fn build(
    line: &Line,
    format: &Format,
    shown: &[u8],
    cut: usize,
    query: &str,
    hit: Style,
) -> Text<'static> {
    let colour = format.colour();
    let display = DisplayText::from_bytes(shown, colour);
    let mut text = if colour && display.as_str().contains('\x1b') {
        // `DisplayText` keeps only SGR, which ansi-to-tui parses; should it
        // still refuse the text, it is shown without colour.
        display.as_str().into_text().map_or_else(
            |_| plain(&DisplayText::from_bytes(shown, false)),
            |text| lossy(text, format.theme.profile()),
        )
    } else {
        plain(&display)
    };
    // ansi-to-tui drops a trailing empty line; `DisplayText`'s lines are
    // the screen's.
    while text.lines.len() < display.lines().len() {
        text.lines.push(TextLine::default());
    }
    // A caller's empty style (as `text` passes): nothing to light.
    if !query.is_empty() && hit != Style::new() {
        for screen_line in &mut text.lines {
            search::highlight(screen_line, query, hit);
        }
    }
    if format.meta {
        let prefix = meta(line, format);
        if !prefix.is_empty() {
            text.lines[0].spans.insert(0, Span::raw(prefix));
        }
    }
    if cut > 0 {
        let notice = Span::styled(
            format!(" … [{cut} bytes not shown]"),
            format.style(Role::Muted),
        );
        if let Some(last) = text.lines.last_mut() {
            last.spans.push(notice);
        }
    }
    text
}

/// `display`'s lines as unstyled text, line by line as `DisplayText`
/// splits them (why not `Text::raw`: it splits with `str::lines`, which
/// drops a trailing empty line `DisplayText` keeps).
fn plain(display: &DisplayText) -> Text<'static> {
    Text::from(
        display
            .lines()
            .map(|l| TextLine::raw(l.to_owned()))
            .collect::<Vec<_>>(),
    )
}

/// Initial buffer capacity for [`meta`]: fits a `short-iso` timestamp
/// (`YYYY-MM-DDTHH:MM:SS+HHMM `, 25 bytes) plus a typical origin and `": "`
/// in one allocation.
const META_CAPACITY: usize = 64;

/// `time origin: `, the parts that are known.
pub(crate) fn meta(line: &Line, format: &Format) -> String {
    let mut prefix = String::with_capacity(META_CAPACITY);
    if let Some(time) = line.time {
        // Writing to a String cannot fail.
        let _ = write!(
            prefix,
            "{} ",
            time.to_zoned_datetime(format.zone.clone())
                .strftime("%Y-%m-%dT%H:%M:%S%z")
        );
    }
    if !line.origin.is_empty() {
        let cut = &line.origin[..line.origin.len().min(ORIGIN_CAP)];
        // One line: an origin with a newline shows its first.
        if let Some(plain) = DisplayText::plain_slice(cut) {
            prefix.push_str(plain.split('\n').next().unwrap_or_default());
        } else {
            let origin = DisplayText::from_bytes(cut, false);
            prefix.push_str(origin.lines().next().unwrap_or_default());
        }
        prefix.push_str(": ");
    }
    prefix
}

/// `time` in `zone` to the second, with its offset: `short-iso`.
pub(crate) fn local(time: Timestamp, zone: &TimeZone) -> String {
    time.to_zoned_datetime(zone.clone())
        .strftime("%Y-%m-%dT%H:%M:%S%z")
        .to_string()
}

/// `text`'s colours in `profile`: RGB and 256 colours brought down by
/// anstyle-lossy, as the palette is.
fn lossy(mut text: Text<'static>, profile: Profile) -> Text<'static> {
    if matches!(profile, Profile::TrueColor | Profile::Ascii) {
        return text;
    }
    for line in &mut text.lines {
        lossy_line(line, profile);
    }
    text
}

/// [`lossy`] for one line.
pub(crate) fn lossy_line(line: &mut TextLine<'_>, profile: Profile) {
    if matches!(profile, Profile::TrueColor | Profile::Ascii) {
        return;
    }
    for span in &mut line.spans {
        span.style = style_in(span.style, profile);
    }
}

/// `style`'s colours in `profile` ([`colour_in`]): the log spans' and the
/// announcements' one conversion.
pub(crate) fn style_in(style: Style, profile: Profile) -> Style {
    Style {
        fg: style.fg.map(|c| colour_in(c, profile)),
        bg: style.bg.map(|c| colour_in(c, profile)),
        underline_color: style.underline_color.map(|c| colour_in(c, profile)),
        ..style
    }
}

/// `colour` in `profile`: anstyle-lossy passes what already fits. Reset
/// and the 16 named colours pass as they are, before the conversion:
/// ratatui-core's `From<Color> for anstyle::Color` panics on `Reset`.
fn colour_in(colour: Color, profile: Profile) -> Color {
    if !matches!(colour, Color::Rgb(..) | Color::Indexed(_)) {
        return colour;
    }
    let anstyle = anstyle::Color::from(colour);
    match profile {
        Profile::TrueColor | Profile::Ascii => colour,
        Profile::Ansi256 => Color::from(anstyle_lossy::color_to_xterm(anstyle)),
        Profile::Ansi => Color::from(anstyle_lossy::color_to_ansi(
            anstyle,
            anstyle_lossy::palette::VGA,
        )),
    }
}

#[cfg(test)]
mod tests;
