//! Tables in proto-inline's reviewed `docker ps` look (term-ui spec,
//! "Tables"): tabled's rounded style with a rule between rows, bold centred
//! headings, the border in the `Border` role, per-cell roles and
//! right-aligned columns from the caller, an optional maximum column
//! width, fitted to the terminal (the widest column wraps first, each
//! cell's lines at words, or at any character in a column the caller
//! marks) and of natural width when stdout isn't one. A terminal too
//! narrow for a character a cell gets a line saying so instead. Rows
//! across every column, bold (`sb list`'s later repositories, a lone
//! heading over several columns, and a title above the headings, as
//! bench's Speedtest table had), through tabled's `Span`. And a ruled
//! look, `sb bench`'s: no border, no rules, a two-space gap between
//! columns, muted headings aligned as their columns, minimum column
//! widths and bold cells (term-ui spec, "Tables", the ruled look).
//! <https://docs.rs/tabled/0.22.0/tabled/>

use std::borrow::Cow;
use std::io::Write;

use sb_cli_core::exit::output_error;
use sb_cli_core::theme::{self, Role, Theme};
use tabled::builder::Builder;
use tabled::grid::dimension::Estimate;
use tabled::settings::formatting::{AlignmentStrategy, TrimStrategy};
use tabled::settings::object::{Columns, Rows, Segment};
use tabled::settings::peaker::Priority;
use tabled::settings::span::ColumnSpan;
use tabled::settings::style::BorderColor;
use tabled::settings::themes::BorderCorrection;
use tabled::settings::{Alignment, Color, Padding, Style, Width};

use crate::DisplayText;
use crate::style::{table_colour, table_style};

/// One cell: its text and, optionally, the theme role it is drawn in.
#[derive(Clone, Debug)]
pub struct Cell {
    text: String,
    role: Option<Role>,
    bold: bool,
}

impl Cell {
    /// A cell of plain text, in the terminal's default colour.
    pub fn new(text: impl Into<String>) -> Self {
        Cell {
            text: text.into(),
            role: None,
            bold: false,
        }
    }

    /// Draw this cell in `role`'s colour (when colour is on).
    #[must_use]
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// Draw this cell bold (when colour is on), in its role's colour if
    /// it has one (bench's `Average`).
    #[must_use]
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
}

impl From<&str> for Cell {
    fn from(text: &str) -> Self {
        Cell::new(text)
    }
}

impl From<String> for Cell {
    fn from(text: String) -> Self {
        Cell::new(text)
    }
}

/// A table: an optional title, headings, rows of cells, right-aligned
/// columns and an optional maximum column width (sb-go's `docker ps` caps
/// at 100), and rows that span every column (`sb list`).
#[derive(Clone, Debug, Default)]
pub struct Table {
    /// A row across every column above the headings (`Table::titled`).
    title: Option<String>,
    headings: Vec<String>,
    rows: Vec<Vec<Cell>>,
    /// The rows (by index in `rows`) that span every column.
    spanning: Vec<usize>,
    /// Whether the one heading spans every column.
    spanning_heading: bool,
    right: Vec<usize>,
    anywhere: Vec<usize>,
    max_column_width: Option<usize>,
    /// The ruled look ([`Table::ruled`]) rather than the boxed one.
    ruled: bool,
    /// Each column's minimum width, its gap included: (column, width).
    min_widths: Vec<(usize, usize)>,
}

impl Table {
    /// A table with these headings and no rows yet.
    pub fn new<I, S>(headings: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Table {
            headings: headings.into_iter().map(Into::into).collect(),
            ..Table::default()
        }
    }

    /// A table in the ruled look (`sb bench`'s): no border, no rule
    /// between rows, a two-space gap after each left-aligned column but
    /// the last and before each right-aligned column but the first (and
    /// before a left-aligned column after a right-aligned one), these
    /// headings in Muted and aligned as their columns (no heading row when
    /// there are none), and no line ending in a space. tabled's
    /// `Style::empty()`
    /// (<https://docs.rs/tabled/0.22.0/tabled/settings/style/struct.Style.html#method.empty>)
    /// and `Padding`
    /// (<https://docs.rs/tabled/0.22.0/tabled/settings/struct.Padding.html>).
    pub fn ruled<I, S>(headings: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Table {
            ruled: true,
            ..Table::new(headings)
        }
    }

    /// Make column `index` at least `width` wide, its gap included
    /// (bench's 21-wide label column), through tabled's `Width::increase`
    /// (<https://docs.rs/tabled/0.22.0/tabled/settings/width/struct.Width.html#method.increase>),
    /// which widens a cell's text, its padding aside.
    #[must_use]
    pub fn min_width(mut self, index: usize, width: usize) -> Self {
        self.min_widths.push((index, width));
        self
    }

    /// Align column `index` (from 0) to the right.
    #[must_use]
    pub fn right_align(mut self, index: usize) -> Self {
        self.right.push(index);
        self
    }

    /// Wrap column `index`'s cells at any character rather than at spaces
    /// (its heading still wraps at words): for text whose spaces are
    /// padding, such as `docker ps`'s aligned bindings.
    #[must_use]
    pub fn wrap_anywhere(mut self, index: usize) -> Self {
        self.anywhere.push(index);
        self
    }

    /// Wrap any column wider than `width` (at word boundaries).
    #[must_use]
    pub fn max_column_width(mut self, width: usize) -> Self {
        self.max_column_width = Some(width);
        self
    }

    /// Add a row, one cell per heading (tabled pads a short row and widens
    /// the table for a long one).
    pub fn row<I, C>(&mut self, cells: I)
    where
        I: IntoIterator<Item = C>,
        C: Into<Cell>,
    {
        self.rows.push(cells.into_iter().map(Into::into).collect());
    }

    /// A table whose one heading spans every column, bold and centred
    /// (`sb list`'s first repository, over the tag and its `sb install`).
    pub fn spanning(heading: impl Into<String>) -> Self {
        Table {
            headings: vec![heading.into()],
            spanning_heading: true,
            ..Table::default()
        }
    }

    /// A table with a title row across every column, then a row of these
    /// headings, both bold and centred, and no rows yet (bench's Speedtest
    /// table, over `Node | Upload | Download | Latency`). The title wraps
    /// across the whole table when it is fitted, and widens the columns
    /// when it is the widest record.
    pub fn titled<I, S>(title: impl Into<String>, headings: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Table {
            title: Some(title.into()),
            ..Table::new(headings)
        }
    }

    /// Add a row of `text` across every column, bold and centred as a
    /// heading (`sb list`'s later repositories: term-ui spec, "Tables",
    /// amended by the ansible spec), through tabled's `Span`
    /// (<https://docs.rs/tabled/0.22.0/tabled/settings/span/struct.Span.html>).
    pub fn spanning_row(&mut self, text: impl Into<String>) {
        self.spanning.push(self.rows.len());
        self.rows.push(vec![Cell::new(text)]);
    }

    /// How many records come before the rows: the headings (none for a
    /// ruled table without any), and the title above them when there is
    /// one.
    fn heading_rows(&self) -> usize {
        usize::from(!(self.ruled && self.headings.is_empty())) + usize::from(self.title.is_some())
    }

    /// The padding of column `column` of `columns`: tabled's default, a
    /// space on either side, in the boxed look; in the ruled look the
    /// two-space gap where [`Table::ruled`] puts it (before a left-aligned
    /// column after a right-aligned one too), and none otherwise.
    fn padding(&self, column: usize, columns: usize) -> (usize, usize) {
        if !self.ruled {
            return (1, 1);
        }
        let right = |column: usize| self.right.contains(&column);
        if right(column) {
            (if column > 0 { GAP } else { 0 }, 0)
        } else {
            let left = if column > 0 && right(column - 1) {
                GAP
            } else {
                0
            };
            (left, if column + 1 < columns { GAP } else { 0 })
        }
    }

    /// `table` in this table's look: its style and each column's padding.
    fn look(&self, table: &mut tabled::Table) {
        if !self.ruled {
            table.with(Style::modern_rounded());
            return;
        }
        table.with(Style::empty());
        let columns = table.count_columns();
        for column in 0..columns {
            let (left, right) = self.padding(column, columns);
            table.modify(Columns::one(column), Padding::new(left, right, 0, 0));
        }
    }

    /// The records (the first is 0) that span every column: the title of
    /// a [`Table::titled`], the heading row of a [`Table::spanning`], and
    /// each spanning row.
    fn spans(&self) -> Vec<usize> {
        let head = self.heading_rows();
        (self.title.is_some() || self.spanning_heading)
            .then_some(0)
            .into_iter()
            .chain(self.spanning.iter().map(|row| row + head))
            .collect()
    }

    /// The table as text: in `theme`'s colours when `colour` is on (none
    /// under `ascii`, bold included), fitted to `width` when given. Below
    /// the narrowest table that width can hold (a character a cell), a
    /// line saying so instead.
    #[must_use]
    pub fn render(&self, theme: &Theme, colour: bool, width: Option<usize>) -> String {
        // Every title, heading and cell is sanitized here, with its own colour
        // dropped (term-ui spec, "Escape handling"): a container label is
        // untrusted text. The table's colour is added after, by tabled.
        let title = self.title.as_deref().map(shown);
        let headings: Vec<Cow<'_, str>> = self.headings.iter().map(|text| shown(text)).collect();
        let rows: Vec<Vec<Cow<'_, str>>> = self
            .rows
            .iter()
            .map(|row| row.iter().map(|cell| shown(&cell.text)).collect())
            .collect();
        let spans = self.spans();
        let head = self.heading_rows();
        let (reused, widths, inner) =
            match self.widths(title.as_deref(), &headings, &rows, &spans, width) {
                Ok(fitted) => fitted,
                Err(too_narrow) => return too_narrow,
            };
        let mut table = if let Some(probe) = reused {
            probe
        } else {
            self.build_wrapped(title.as_deref(), &headings, &rows, &spans, &widths, inner)
        };
        // Each line of a wrapped cell aligned on its own (tabled aligns a
        // multi-line cell as one block by default), without the spaces
        // wrapping at words leaves at line ends.
        // https://docs.rs/tabled/0.22.0/tabled/settings/formatting/enum.AlignmentStrategy.html
        table
            .modify(Segment::all(), AlignmentStrategy::PerLine)
            .modify(Segment::all(), TrimStrategy::Horizontal);
        for &index in &self.right {
            table.modify(Columns::one(index), Alignment::right());
        }
        // After the columns' alignment, so headings (and a title) stay
        // centred, as the spanning rows are; a ruled table's headings
        // keep their columns' alignment.
        if !self.ruled {
            table.modify(Rows::new(..head), Alignment::center());
        }
        for &record in &spans {
            table.modify(Rows::one(record), Alignment::center());
        }
        // The theme's colours, and bold headings only where the theme has
        // colour at all (every role has one, except under `ascii`): `ascii`
        // and colour off write no SGR codes. A ruled table has no border
        // and Muted headings.
        if self.ruled {
            if let Some(muted) = table_colour(theme, Role::Muted, colour) {
                table.modify(Rows::new(..head), muted);
            }
        } else if let Some(border) = table_colour(theme, Role::Border, colour) {
            table.modify(Segment::all(), BorderColor::filled(border));
            table.modify(Rows::new(..head), Color::BOLD);
            for &record in &spans {
                table.modify(Rows::one(record), Color::BOLD);
            }
        }
        self.paint_cells(&mut table, theme, colour, head);
        // The cells already fit these widths; a column whose cells wrapped
        // at words keeps the width the fit gave it.
        // https://docs.rs/tabled/0.22.0/tabled/settings/width/struct.Width.html#method.list
        table.with(Width::list(widths));
        // The rules above and below a spanning row without the joints of
        // the columns it crosses
        // (<https://docs.rs/tabled/0.22.0/tabled/settings/themes/struct.BorderCorrection.html>).
        if !spans.is_empty() {
            table.with(BorderCorrection::span());
        }
        let text = table.to_string();
        if self.ruled { trimmed(&text) } else { text }
    }

    /// Build the `tabled::Table` with every cell wrapped to `widths`.
    fn build_wrapped(
        &self,
        title: Option<&str>,
        headings: &[Cow<'_, str>],
        rows: &[Vec<Cow<'_, str>>],
        spans: &[usize],
        widths: &[usize],
        inner: usize,
    ) -> tabled::Table {
        // Each cell wrapped to its column here, a line at a time, then
        // drawn at those widths (why not tabled's own wrap: `wrapped`).
        // Every column has a width: they come from the same cells. A
        // spanning cell has every column's width and the borders between
        // them, as tabled counts them.
        let head = self.heading_rows();
        let across = widths.iter().sum::<usize>() + inner;
        let columns = widths.len();
        let fit = |text: &str, record: usize, column: usize, words: bool| {
            let (width, padded) = if spans.contains(&record) {
                (Some(across), 0)
            } else {
                (widths.get(column).copied(), column)
            };
            let (left, right) = self.padding(padded, columns);
            width.map_or_else(
                || text.to_owned(),
                |width| wrapped(text, width.saturating_sub(left + right), words).into_owned(),
            )
        };
        // The title is a record of its own, spread across every column as
        // the spanning rows are. Why not tabled's `Panel::header`
        // (<https://docs.rs/tabled/0.22.0/tabled/settings/struct.Panel.html#method.header>),
        // which draws the same spread record: it is added after the build,
        // but the title must be in the widths probe and wrapped to the
        // table's width first, as every spanning record is, and share
        // their index list for the alignment, the bold and the rules.
        let mut builder = Builder::default();
        if let Some(title) = title {
            builder.push_record([fit(title, 0, 0, true)]);
        }
        if head > usize::from(title.is_some()) {
            let heading_record = head - 1;
            builder.push_record(
                headings
                    .iter()
                    .enumerate()
                    .map(|(j, text)| fit(text, heading_record, j, true)),
            );
        }
        for (i, row) in rows.iter().enumerate() {
            let words = |j| !self.anywhere.contains(&j) || self.spanning.contains(&i);
            builder.push_record(
                row.iter()
                    .enumerate()
                    .map(|(j, text)| fit(text, i + head, j, words(j))),
            );
        }
        let mut table = builder.build();
        for &record in spans {
            table.modify((record, 0), ColumnSpan::spread());
        }
        self.look(&mut table);
        table
    }

    /// Paint non-empty body cells, caching each `(role, bold)` colour once
    /// per render.
    fn paint_cells(&self, table: &mut tabled::Table, theme: &Theme, colour: bool, head: usize) {
        type StyleKey = (Option<Role>, bool);
        let mut style_cache: Vec<(StyleKey, Option<Color>)> = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            for (j, cell) in row.iter().enumerate() {
                // An empty cell gets no codes: with none, a ruled line's
                // padding before it is trailing and dropped.
                if cell.text.is_empty() {
                    continue;
                }
                let key = (cell.role, cell.bold);
                let paint = if let Some((_, cached)) = style_cache.iter().find(|(k, _)| *k == key) {
                    cached.clone()
                } else {
                    let computed = table_style(theme, cell.role, cell.bold, colour);
                    style_cache.push((key, computed.clone()));
                    computed
                };
                if let Some(paint) = paint {
                    table.modify((i + head, j), paint);
                }
            }
        }
    }

    /// The columns' widths, padding included: their natural widths, capped
    /// at the maximum column width, then fitted to `width` with the widest
    /// column narrowed first, as tabled's `Wrap` chooses them
    /// (<https://docs.rs/tabled/0.22.0/tabled/settings/width/struct.Wrap.html#method.priority>,
    /// `Priority::max`), and how many vertical borders are between them.
    /// Returns the unmutated `probe` table when no cell needed wrapping or
    /// min-width padding, so `render` avoids building a second table.
    /// `Err` is the line saying so, when `width` is below the narrowest
    /// table.
    fn widths(
        &self,
        title: Option<&str>,
        headings: &[Cow<'_, str>],
        rows: &[Vec<Cow<'_, str>>],
        spans: &[usize],
        width: Option<usize>,
    ) -> Result<(Option<tabled::Table>, Vec<usize>, usize), String> {
        let mut builder = Builder::default();
        if let Some(title) = title {
            builder.push_record([title.to_owned()]);
        }
        if self.heading_rows() > usize::from(title.is_some()) {
            builder.push_record(headings.iter().map(|s| s.as_ref().to_owned()));
        }
        for row in rows {
            builder.push_record(row.iter().map(|s| s.as_ref().to_owned()));
        }
        let mut probe = builder.build();
        self.look(&mut probe);
        for &record in spans {
            probe.modify((record, 0), ColumnSpan::spread());
        }
        let columns = probe.count_columns();
        if let Some(width) = width {
            let needed = self.narrowest(columns);
            if width < needed {
                return Err(format!(
                    "Too narrow for the table: it needs {needed} columns, the terminal has {width}."
                ));
            }
        }
        // When no min-width padding is requested and the natural widths
        // already fit every constraint, `probe` is untouched and can be
        // rendered directly without building a second table.
        if self.min_widths.is_empty() && (spans.is_empty() || self.max_column_width.is_none()) {
            let mut dimension = probe.get_dimension().clone();
            dimension.estimate(probe.get_records(), probe.get_config());
            let widths = dimension.get_widths().map_or_default(<[usize]>::to_vec);
            let cols = widths.len();
            let cfg = probe.get_config();
            let inner = (1..cols)
                .filter(|&column| cfg.has_vertical(column, cols))
                .count();
            // `SpannedConfig::count_vertical` (via `ColoredConfig: Deref`,
            // papergrid 0.18.0) counts every vertical border as tabled's own
            // `get_table_total_width` does.
            let total = widths.iter().sum::<usize>() + cfg.count_vertical(cols);
            let fits_max = self.max_column_width.is_none_or(|max| {
                widths.iter().enumerate().all(|(col, &w)| {
                    let (left, right) = self.padding(col, cols);
                    w.saturating_sub(left + right) <= max
                })
            });
            let fits_width = width.is_none_or(|limit| total <= limit);
            if fits_max && fits_width {
                return Ok((Some(probe), widths, inner));
            }
        }
        for &(column, min) in &self.min_widths {
            let (left, right) = self.padding(column, columns);
            probe.modify(
                Columns::one(column),
                Width::increase(min.saturating_sub(left + right)),
            );
        }
        if let Some(max) = self.max_column_width {
            probe.modify(Columns::new(..), Width::wrap(max));
        }
        if let Some(width) = width {
            probe.with(Width::wrap(width).priority(Priority::max(true)));
        }
        // The widths tabled draws at, estimated as `Table::total_width`
        // does when nothing set them.
        let mut dimension = probe.get_dimension().clone();
        dimension.estimate(probe.get_records(), probe.get_config());
        let widths = dimension.get_widths().map_or_default(<[usize]>::to_vec);
        // The vertical borders between the columns, as tabled draws them
        // (papergrid's `has_vertical`; its span width sums the same).
        let columns = widths.len();
        let inner = (1..columns)
            .filter(|&column| probe.get_config().has_vertical(column, columns))
            .count();
        Ok((None, widths, inner))
    }

    /// The width of the narrowest table of `columns` columns in this
    /// look: a character a cell, computed arithmetically for tabled's
    /// `Style::modern_rounded` and `Style::empty` layouts (why not
    /// `tabled::Table::total_width` on a throwaway 1-row table: avoids
    /// allocating and styling an extra table on every `render`; pinned
    /// against `total_width()` in `narrowest_matches_tabled_total_width`).
    /// A wide character
    /// (CJK, emoji) needs two; in a one-character column tabled draws it
    /// as `�`.
    fn narrowest(&self, columns: usize) -> usize {
        if !self.ruled {
            // `Style::modern_rounded`: outer borders + inner borders + per
            // column (1 left pad + 1 char + 1 right pad) = columns * 4 + 1
            // (for 0 columns tabled still counts one vertical border = 1).
            return columns * 4 + 1;
        }
        // `Style::empty`: no borders, 1 char + column padding per column.
        (0..columns)
            .map(|column| {
                let (left, right) = self.padding(column, columns);
                left + 1 + right
            })
            .sum()
    }

    /// Print the table on stdout: fitted to the terminal there (console's
    /// `size_checked`, none when stdout isn't a terminal, so piped output
    /// keeps its natural width), in colour as stdout's choice says.
    ///
    /// # Errors
    ///
    /// The [`OutputError`](sb_cli_core::exit::OutputError) when stdout
    /// can't be written (its reader went away, say).
    pub fn print(&self) -> Result<(), sb_cli_core::exit::OutputError> {
        let width = crate::stdout_width();
        let colour = crate::colour_on(crate::Stream::Stdout);
        let text = self.render(theme::current(), colour, width);
        // Recorded for the blank line at the end (cli-core's `tail`).
        writeln!(
            sb_cli_core::tail::Tracked::stdout(std::io::stdout()),
            "{text}"
        )
        .map_err(output_error)
    }
}

/// The ruled look's gap between two columns.
const GAP: usize = 2;

/// `text` without the spaces at the end of each line: a ruled line's
/// padding after its last cell (an empty cell's, or a short one's), the
/// codes closed before it. Why not tabled: tabled 0.22 and papergrid 0.18
/// always fill a cell to its column's width, and have no setting to leave
/// a line's last cell unpadded (checked `settings::formatting`,
/// `Padding`, `Width`; `TrimStrategy` trims a cell's own text before it is
/// aligned, not the fill).
fn trimmed(text: &str) -> String {
    let mut lines = text.lines().map(|line| line.trim_end_matches(' '));
    let mut out = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        out.push('\n');
        out.push_str(line);
    }
    out
}

/// `text` wrapped to `width` columns: each of its lines on its own,
/// through [`crate::text::wrap_line`] (tabled's `Wrap::wrap`), at words
/// when `words` is set, else at any character. A piece that held only
/// spaces (the space after a full line, or a run of padding) is dropped;
/// a blank line of the cell's own is kept.
///
/// Why not tabled's `Width::wrap(..).keep_words(true)` on the table
/// (ui-L3, tabled 0.22.0, its `wrap_text_keeping_words`, which hands
/// text without escapes to `wrap_text_keeping_words_noansi`): it reads
/// a cell's `\n` as a character of a word, so after a line break the next
/// line goes on counting from the last one; it moves the space after a
/// full line to the next line, leaving a blank one when the next word
/// doesn't fit beside it; it takes a binding's padding for word breaks;
/// and below a character a cell it empties cells, a column at a time.
fn wrapped(text: &str, width: usize, words: bool) -> Cow<'_, str> {
    if !text.contains('\n')
        && (text.trim().is_empty() || console::measure_text_width(text) <= width)
    {
        return Cow::Borrowed(text);
    }
    let mut lines = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            lines.push(line.to_owned());
            continue;
        }
        lines.extend(crate::text::wrap_line(line, width, words));
    }
    Cow::Owned(lines.join("\n"))
}

/// `text` as a cell shows it: [`DisplayText`] without colour, its lines
/// joined by `\n` again, which tabled splits a cell's lines at. Why not
/// tabled's `Charset::clean()`: it drops only the ESC byte and other C0,
/// leaving sequence payloads, DEL and C1.
fn shown(text: &str) -> Cow<'_, str> {
    if let Some(plain) = DisplayText::plain_slice(text.as_bytes()) {
        return Cow::Borrowed(plain);
    }
    Cow::Owned(
        DisplayText::from_bytes(text.as_bytes(), false)
            .as_str()
            .to_owned(),
    )
}

#[cfg(test)]
mod tests;
