use super::*;
use crate::style::sgr::{colour_codes, of_kind};
use sb_cli_core::theme::{Palette, Profile};

/// A `docker ps`-like table, as proto-inline's reviewed one.
fn containers() -> Table {
    let mut table = Table::new(["Container", "Status", "Traefik Port", "Port Bindings"])
        .right_align(2)
        .right_align(3);
    table.row([
        Cell::new("authelia"),
        Cell::new("running").role(Role::Ok),
        Cell::new("9091"),
        Cell::new(""),
    ]);
    table.row([
        Cell::new("plex"),
        Cell::new("running").role(Role::Ok),
        Cell::new("32400"),
        Cell::new("0.0.0.0:32400->32400/tcp"),
    ]);
    table.row([
        Cell::new("sonarr"),
        Cell::new("exited (1)").role(Role::Problem),
        Cell::new("8989"),
        Cell::new(""),
    ]);
    table
}

/// A wider one, nearer real data (several bindings, one per line), so
/// 120 and 70 columns wrap too.
fn wide() -> Table {
    let mut table = containers();
    table.row([
        Cell::new("a-container-with-a-very-long-descriptive-name"),
        Cell::new("running (healthy) for three days").role(Role::Ok),
        Cell::new("8080"),
        Cell::new("0.0.0.0:8080->8080/tcp\n[::]:8080->8080/tcp\n0.0.0.0:8443->8443/tcp"),
    ]);
    table
}

fn plain() -> Theme {
    Theme::resolve(&Palette::default(), Profile::Ascii)
}

/// The reviewed look, at its natural width.
#[test]
fn a_table_draws_the_reviewed_look() {
    insta::assert_snapshot!(containers().render(&plain(), false, None), @r"
        ╭───────────┬────────────┬──────────────┬──────────────────────────╮
        │ Container │   Status   │ Traefik Port │      Port Bindings       │
        ├───────────┼────────────┼──────────────┼──────────────────────────┤
        │ authelia  │ running    │         9091 │                          │
        ├───────────┼────────────┼──────────────┼──────────────────────────┤
        │ plex      │ running    │        32400 │ 0.0.0.0:32400->32400/tcp │
        ├───────────┼────────────┼──────────────┼──────────────────────────┤
        │ sonarr    │ exited (1) │         8989 │                          │
        ╰───────────┴────────────┴──────────────┴──────────────────────────╯
        ");
}

/// Fitted to 120, 70 and 50 columns: never wider, the widest column
/// wrapping first.
#[test]
fn a_table_fits_the_terminal() {
    for width in [120, 70, 50] {
        // The wide sample is wider than each, so each really wraps.
        let natural = wide().render(&plain(), false, None);
        assert!(
            natural
                .lines()
                .any(|l| console::measure_text_width(l) > width)
        );
        let text = wide().render(&plain(), false, Some(width));
        for line in text.lines() {
            assert!(
                console::measure_text_width(line) <= width,
                "{width}: {line:?}"
            );
        }
    }
    insta::assert_snapshot!(containers().render(&plain(), false, Some(50)), @r"
        ╭───────────┬────────────┬───────────┬───────────╮
        │ Container │   Status   │  Traefik  │   Port    │
        │           │            │   Port    │ Bindings  │
        ├───────────┼────────────┼───────────┼───────────┤
        │ authelia  │ running    │      9091 │           │
        ├───────────┼────────────┼───────────┼───────────┤
        │ plex      │ running    │     32400 │ 0.0.0.0:3 │
        │           │            │           │ 2400->324 │
        │           │            │           │    00/tcp │
        ├───────────┼────────────┼───────────┼───────────┤
        │ sonarr    │ exited (1) │      8989 │           │
        ╰───────────┴────────────┴───────────┴───────────╯
        ");
}

/// A maximum column width wraps a long cell, at words.
#[test]
fn a_long_cell_wraps_at_the_maximum_width() {
    let mut table = Table::new(["Name", "Notes"]).max_column_width(10);
    table.row(["x", "one two three four"]);
    let text = table.render(&plain(), false, None);
    assert!(
        text.lines()
            .all(|l| console::measure_text_width(l) <= 1 + 6 + 1 + 12 + 1)
    );
    assert!(
        text.contains("│ one two    │") && text.contains("│ three four │"),
        "{text}"
    );
}

/// A wrapped line that ends at the column's width is followed by the
/// next words, not by a blank line: a space after a full line, and a
/// cell's own line break after one (ui-L3).
#[test]
fn a_wrapped_cell_has_no_blank_line_at_the_width() {
    let mut table = Table::new(["Status"]);
    table.row(["created (failed to start)"]);
    table.row(["abcdef\nghijkl"]);
    // A blank line of the cell's own stays, wrapped or not.
    table.row(["a\n\nb"]);
    let mut own = Table::new(["Status"]);
    own.row(["a\n\nb"]);
    let text = own.render(&plain(), false, None);
    assert!(
        text.contains("│ a      │\n│        │\n│ b      │"),
        "{text}"
    );
    insta::assert_snapshot!(table.render(&plain(), false, Some(10)), @r"
        ╭────────╮
        │ Status │
        ├────────┤
        │ create │
        │ d (fai │
        │ led to │
        │ start) │
        ├────────┤
        │ abcdef │
        │ ghijkl │
        ├────────┤
        │ a      │
        │        │
        │ b      │
        ╰────────╯
        ");
}

/// A padded binding wraps as one piece of text, its padding kept,
/// and each binding starts its own line (ui-L3). Headings still wrap
/// at words.
#[test]
fn a_padded_binding_stays_whole() {
    let mut table = Table::new(["Port Bindings"])
        .right_align(0)
        .wrap_anywhere(0);
    table.row(["0.0.0.0: 8080->   80/tcp\n[::1]: 8080->   80/tcp"]);
    insta::assert_snapshot!(table.render(&plain(), false, Some(16)), @r"
        ╭──────────────╮
        │     Port     │
        │   Bindings   │
        ├──────────────┤
        │ 0.0.0.0: 808 │
        │ 0->   80/tcp │
        │ [::1]: 8080- │
        │   >   80/tcp │
        ╰──────────────╯
        ");
}

/// Below the narrowest table (one character a cell), the table says
/// so instead of drawing empty cells; at that width, every cell shows
/// a character (ui-L3).
#[test]
fn a_terminal_below_the_minimum_says_so() {
    insta::assert_snapshot!(
        containers().render(&plain(), false, Some(16)),
        @"Too narrow for the table: it needs 17 columns, the terminal has 16."
    );
    let narrowest = containers().render(&plain(), false, Some(17));
    // The heading line: every body row has an empty binding cell.
    let heading = narrowest.lines().nth(1).expect("a heading line");
    assert!(
        heading
            .split('│')
            .filter(|cell| !cell.is_empty())
            .all(|cell| !cell.trim().is_empty()),
        "{narrowest}"
    );
    assert!(
        narrowest
            .lines()
            .all(|l| console::measure_text_width(l) <= 17),
        "{narrowest}"
    );
}

/// `sb list`'s search table: the first repository as the heading
/// across both columns, each later one a spanning row, centred.
fn search() -> Table {
    let mut table = Table::spanning("Saltbox");
    table.row(["plex", "sb install plex"]);
    table.row(["plex-autoscan", "sb install plex-autoscan"]);
    table.spanning_row("Sandbox");
    table.row(["plex-meta-manager", "sb install sandbox-plex-meta-manager"]);
    table
}

#[test]
fn a_spanning_row_crosses_every_column() {
    insta::assert_snapshot!(search().render(&plain(), false, None), @r"
        ╭──────────────────────────────────────────────────────────╮
        │                         Saltbox                          │
        ├───────────────────┬──────────────────────────────────────┤
        │ plex              │ sb install plex                      │
        ├───────────────────┼──────────────────────────────────────┤
        │ plex-autoscan     │ sb install plex-autoscan             │
        ├───────────────────┴──────────────────────────────────────┤
        │                         Sandbox                          │
        ├───────────────────┬──────────────────────────────────────┤
        │ plex-meta-manager │ sb install sandbox-plex-meta-manager │
        ╰───────────────────┴──────────────────────────────────────╯
        ");
}

/// A spanning row wider than the columns widens them; fitted, it wraps
/// across the whole table, not one column.
#[test]
fn a_spanning_row_fits_the_table() {
    let mut table = Table::spanning("Saltbox");
    table.row(["a", "b"]);
    table.spanning_row("Saltbox-mod, a long section name");
    insta::assert_snapshot!(table.render(&plain(), false, None), @r"
        ╭──────────────────────────────────╮
        │             Saltbox              │
        ├─────────────────┬────────────────┤
        │ a               │ b              │
        ├─────────────────┴────────────────┤
        │ Saltbox-mod, a long section name │
        ╰──────────────────────────────────╯
        ");
    insta::assert_snapshot!(table.render(&plain(), false, Some(20)), @r"
        ╭────────────────╮
        │    Saltbox     │
        ├────────┬───────┤
        │ a      │ b     │
        ├────────┴───────┤
        │ Saltbox-mod, a │
        │  long section  │
        │      name      │
        ╰────────────────╯
        ");
}

/// A `Table::spanning` heading wider than the first column wraps across
/// the whole table when fitted, not inside that column.
#[test]
fn a_spanning_heading_wraps_across_the_table() {
    let mut table = Table::spanning("Saltbox, the first section");
    table.row(["a", "b"]);
    insta::assert_snapshot!(table.render(&plain(), false, Some(20)), @r"
        ╭───────────────╮
        │ Saltbox, the  │
        │ first section │
        ├───────┬───────┤
        │ a     │ b     │
        ╰───────┴───────╯
        ");
}

/// Only a `Table::spanning` heading spans: one heading of `Table::new`
/// over two columns stays in the first.
#[test]
fn only_a_spanning_heading_spans() {
    let mut table = Table::new(["Name"]);
    table.row(["a", "b"]);
    insta::assert_snapshot!(table.render(&plain(), false, None), @r"
        ╭──────┬───╮
        │ Name │   │
        ├──────┼───┤
        │ a    │ b │
        ╰──────┴───╯
        ");
}

/// With colour, the spanning row is bold as the heading is; without,
/// no codes.
#[test]
fn a_spanning_row_is_bold_with_colour() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let text = search().render(&theme, true, None);
    assert!(text.contains("\x1b[1mSandbox"), "{text:?}");
    assert!(text.contains("\x1b[1mSaltbox"), "{text:?}");
    assert!(!search().render(&theme, false, None).contains('\x1b'));
}

/// bench's Speedtest table: a title across every column, then the
/// column headings, both centred, then the rows with their own
/// alignment.
fn speedtest() -> Table {
    let mut table = Table::titled("Speedtest", ["Node", "Upload", "Download", "Latency"])
        .right_align(1)
        .right_align(2)
        .right_align(3);
    table.row(["Speedtest.net", "90.00 Mbps", "940.00 Mbps", "1.50 ms"]);
    table.row(["Paris, FR", "Test failed", "", ""]);
    table
}

#[test]
fn a_title_row_spans_over_the_headings() {
    insta::assert_snapshot!(speedtest().render(&plain(), false, None), @r"
        ╭─────────────────────────────────────────────────────╮
        │                      Speedtest                      │
        ├───────────────┬─────────────┬─────────────┬─────────┤
        │     Node      │   Upload    │  Download   │ Latency │
        ├───────────────┼─────────────┼─────────────┼─────────┤
        │ Speedtest.net │  90.00 Mbps │ 940.00 Mbps │ 1.50 ms │
        ├───────────────┼─────────────┼─────────────┼─────────┤
        │ Paris, FR     │ Test failed │             │         │
        ╰───────────────┴─────────────┴─────────────┴─────────╯
        ");
}

/// A title wider than the columns widens them; fitted, it wraps across
/// the whole table, and a spanning row after it still spans.
#[test]
fn a_title_row_fits_the_table() {
    let mut table = Table::titled("A title longer than the columns", ["a", "b"]);
    table.row(["x", "y"]);
    table.spanning_row("Later");
    table.row(["z", "w"]);
    insta::assert_snapshot!(table.render(&plain(), false, None), @r"
        ╭─────────────────────────────────╮
        │ A title longer than the columns │
        ├────────────────┬────────────────┤
        │       a        │       b        │
        ├────────────────┼────────────────┤
        │ x              │ y              │
        ├────────────────┴────────────────┤
        │              Later              │
        ├────────────────┬────────────────┤
        │ z              │ w              │
        ╰────────────────┴────────────────╯
        ");
    insta::assert_snapshot!(table.render(&plain(), false, Some(16)), @r"
        ╭─────────────╮
        │   A title   │
        │ longer than │
        │ the columns │
        ├──────┬──────┤
        │  a   │  b   │
        ├──────┼──────┤
        │ x    │ y    │
        ├──────┴──────┤
        │    Later    │
        ├──────┬──────┤
        │ z    │ w    │
        ╰──────┴──────╯
        ");
}

/// With colour, the title and the headings are bold; a cell's role
/// still paints its cell; without colour, no codes.
#[test]
fn a_title_row_is_bold_with_colour() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut table = speedtest();
    table.row([
        Cell::new("Tokyo, JP"),
        Cell::new("Test failed").role(Role::Problem),
    ]);
    let text = table.render(&theme, true, None);
    assert!(text.contains("\x1b[1mSpeedtest"), "{text:?}");
    assert!(text.contains("\x1b[1mNode"), "{text:?}");
    assert!(text.contains("\x1b[1mLatency"), "{text:?}");
    assert!(text.contains(&crate::style::paint(
        &theme,
        Role::Problem,
        true,
        "Test failed"
    )));
    assert!(!text.contains("\x1b[1mSpeedtest.net"), "{text:?}");
    assert!(!speedtest().render(&theme, false, None).contains('\x1b'));
}

/// The title is sanitized as every heading and cell is.
#[test]
fn a_title_is_sanitized() {
    let table = Table::titled("a\x1b[31mb\x07", ["c"]);
    let text = table.render(&plain(), false, None);
    assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
    assert!(text.contains("ab"), "{text:?}");
}

/// A cell made from a `String` or a `&str` holds its text, no role.
#[test]
fn cells_convert_from_text() {
    for cell in [Cell::from("a"), Cell::from(String::from("a"))] {
        assert_eq!(cell.text, "a");
        std::assert_matches!(cell.role, None);
    }
}

/// Colour off, or `ascii`: no escape codes at all, bold included.
#[test]
fn no_colour_writes_no_escape_codes() {
    let truecolor = Theme::resolve(&Palette::default(), Profile::TrueColor);
    assert!(
        !containers()
            .render(&truecolor, false, None)
            .contains('\x1b')
    );
    assert!(!containers().render(&plain(), true, None).contains('\x1b'));
}

/// With colour, every colour code is of the profile's kind, the border
/// and the cells' roles included.
#[test]
fn table_colours_follow_the_profile() {
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi] {
        let theme = Theme::resolve(&Palette::default(), profile);
        let text = containers().render(&theme, true, None);
        let codes = colour_codes(&text);
        assert!(!codes.is_empty(), "{profile:?}");
        assert!(
            codes.iter().all(|c| of_kind(c, profile)),
            "{profile:?}: {codes:?}"
        );
        assert!(text.contains(&crate::style::paint(&theme, Role::Ok, true, "running")));
        assert!(text.contains(&crate::style::paint(
            &theme,
            Role::Problem,
            true,
            "exited (1)"
        )));
        // Headings bold with colour on.
        assert!(text.contains("\x1b[1mContainer"), "{profile:?}: {text:?}");
    }
}

/// A ruled table of bench's Speedtest shape: a 21-wide label column,
/// numbers right-aligned in 13, 13 and 11 wide columns, a failed row's
/// text in the second column.
fn nodes() -> Table {
    let mut table = Table::ruled(["Node", "Upload", "Download", "Latency"])
        .min_width(0, 21)
        .right_align(1)
        .min_width(1, 13)
        .right_align(2)
        .min_width(2, 13)
        .right_align(3)
        .min_width(3, 11);
    table.row(["Speedtest.net", "900.00 Mbps", "950.00 Mbps", "1.00 ms"]);
    table.row([
        Cell::new("Los Angeles, US"),
        Cell::new("Test failed").role(Role::Problem),
    ]);
    table.row(["Tokyo, JP", "600.00 Mbps", "640.00 Mbps", "270.00 ms"]);
    table
}

/// The ruled look: no border, no rule between rows, headings aligned as
/// their columns, the minimum widths counting the two-space gap, and
/// no line ending in a space.
#[test]
fn a_ruled_table_has_no_border_and_fixed_columns() {
    let expected = "\
Node                        Upload     Download    Latency
Speedtest.net          900.00 Mbps  950.00 Mbps    1.00 ms
Los Angeles, US        Test failed
Tokyo, JP              600.00 Mbps  640.00 Mbps  270.00 ms";
    assert_eq!(nodes().render(&plain(), false, None), expected);
    assert_eq!(nodes().render(&plain(), false, Some(80)), expected);
    // A value past its column's minimum widens the column, the gap
    // kept.
    let mut wide = nodes();
    wide.row(["Far", "10000.00 Mbps", "1.00 Mbps", "1.00 ms"]);
    assert_eq!(
        wide.render(&plain(), false, None),
        "\
Node                          Upload     Download    Latency
Speedtest.net            900.00 Mbps  950.00 Mbps    1.00 ms
Los Angeles, US          Test failed
Tokyo, JP                600.00 Mbps  640.00 Mbps  270.00 ms
Far                    10000.00 Mbps    1.00 Mbps    1.00 ms"
    );
}

/// No headings, no heading row: label and value rows only, the value
/// starting after the label column and wrapping at words within the
/// rest of the width.
#[test]
fn a_ruled_table_without_headings_is_its_rows() {
    let mut table = Table::ruled(Vec::<String>::new()).min_width(0, 21);
    table.row(["CPU Cores", "16 @ 3000.000 MHz"]);
    table.row([
        "Skipped",
        "Speedtest unavailable: download release asset \
         \"ookla-speedtest-1.2.0-linux-x86_64.tgz\": error sending request",
    ]);
    assert_eq!(
        table.render(&plain(), false, Some(70)),
        "\
CPU Cores            16 @ 3000.000 MHz
Skipped              Speedtest unavailable: download release asset
                     \"ookla-speedtest-1.2.0-linux-x86_64.tgz\": error
                     sending request"
    );
    // A right-aligned first column has its gap after it.
    let mut first = Table::ruled(Vec::<String>::new()).right_align(0);
    first.row(["1", "x"]);
    first.row(["10", "y"]);
    assert_eq!(first.render(&plain(), false, None), " 1  x\n10  y");
    // A left-aligned column after a right-aligned one keeps a gap (and
    // a right-aligned one after a left-aligned one has both).
    let mut mixed = Table::ruled(["Name", "Num", "Note"]).right_align(1);
    mixed.row(["a", "10", "x"]);
    assert_eq!(
        mixed.render(&plain(), false, None),
        "Name    Num  Note\na        10  x"
    );
    // Too narrow for a character a cell and the gap: said so.
    let mut two = Table::ruled(["a", "b"]);
    two.row(["x", "y"]);
    assert_eq!(two.render(&plain(), false, Some(4)), "a  b\nx  y");
    assert!(
        two.render(&plain(), false, Some(3))
            .starts_with("Too narrow for the table: it needs 4 columns"),
    );
}

/// With colour: headings Muted, a cell in its role, a bold cell bold
/// (in its role, or alone), the padding outside the codes; colour off
/// or `ascii` writes none, bold included.
#[test]
fn a_ruled_table_paints_its_headings_and_cells() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut table = nodes();
    table.row([Cell::new("Average").bold(), Cell::new("820.0 MB/s").bold()]);
    table.row([Cell::new("Label").role(Role::Muted).bold(), Cell::new("x")]);
    // An empty cell with a role: no codes, so no padding left before
    // them.
    table.row([Cell::new("Empty"), Cell::new("").role(Role::Problem)]);
    let text = table.render(&theme, true, None);
    let muted = theme.style(Role::Muted);
    let problem = theme.style(Role::Problem);
    assert!(
        text.starts_with(&format!(
            "{muted}Node{muted:#}{}{muted}Upload{muted:#}",
            " ".repeat(24)
        )),
        "{text:?}"
    );
    assert!(
        text.contains(&format!(
            "Los Angeles, US        {problem}Test failed{problem:#}\n"
        )),
        "{text:?}"
    );
    assert!(
        text.contains(&format!(
            "\n\x1b[1mAverage\x1b[0m{}\x1b[1m820.0 MB/s\x1b[0m\n",
            " ".repeat(17)
        )),
        "{text:?}"
    );
    let bold_muted = muted.bold();
    assert!(
        text.contains(&format!(
            "\n{bold_muted}Label{bold_muted:#}{}x\n",
            " ".repeat(28)
        )),
        "{text:?}"
    );
    assert!(text.ends_with("\nEmpty"), "{text:?}");
    assert!(text.lines().all(|line| !line.ends_with(' ')), "{text:?}");
    for (theme, colour) in [(theme, false), (plain(), true)] {
        assert!(!table.render(&theme, colour, None).contains('\x1b'));
    }
}

/// `narrowest` matches building a single-character-per-column `tabled::Table`
/// across boxed and ruled layouts and column counts.
#[test]
fn narrowest_matches_tabled_total_width() {
    let measure = |table: &Table, columns: usize| {
        let mut builder = Builder::default();
        builder.push_record(vec!["x"; columns]);
        let mut built = builder.build();
        table.look(&mut built);
        built.total_width()
    };
    let boxed = Table::new(["a", "b"]);
    for cols in 0..=6 {
        assert_eq!(boxed.narrowest(cols), measure(&boxed, cols), "boxed {cols}");
    }
    let ruled_left = Table::ruled(["a", "b"]);
    let ruled_right = Table::ruled(["a", "b", "c"]).right_align(1);
    let ruled_all_right = Table::ruled(["a", "b", "c"])
        .right_align(0)
        .right_align(1)
        .right_align(2);
    for (label, table) in [
        ("ruled_left", ruled_left),
        ("ruled_right", ruled_right),
        ("ruled_all_right", ruled_all_right),
    ] {
        for cols in 0..=6 {
            assert_eq!(
                table.narrowest(cols),
                measure(&table, cols),
                "{label} {cols}"
            );
        }
    }
}

/// `widths` reuses the unmutated probe table when constraints fit and
/// falls back to the wrap-and-rebuild path at exact boundaries.
#[test]
fn widths_reuses_probe_only_when_constraints_fit() {
    let table = containers();
    let headings: Vec<Cow<'_, str>> = table.headings.iter().map(|s| shown(s)).collect();
    let rows: Vec<Vec<Cow<'_, str>>> = table
        .rows
        .iter()
        .map(|r| r.iter().map(|c| shown(&c.text)).collect())
        .collect();
    let spans = table.spans();
    let (reused, widths, inner) = table
        .widths(None, &headings, &rows, &spans, None)
        .expect("fits");
    assert!(reused.is_some(), "natural width reuses probe");
    let natural_total = widths.iter().sum::<usize>() + inner + 2;
    assert!(
        table
            .widths(None, &headings, &rows, &spans, Some(natural_total))
            .expect("exact fit")
            .0
            .is_some(),
        "exact terminal width reuses probe"
    );
    assert!(
        table
            .widths(None, &headings, &rows, &spans, Some(natural_total - 1))
            .expect("wraps")
            .0
            .is_none(),
        "one column tighter than natural width falls back to rebuild"
    );
    let max_cell = widths.iter().map(|w| w - 2).max().unwrap_or(0);
    let capped_fit = table.clone().max_column_width(max_cell);
    assert!(
        capped_fit
            .widths(None, &headings, &rows, &spans, None)
            .expect("exact max fit")
            .0
            .is_some(),
        "exact max_column_width reuses probe"
    );
    let capped_wrap = table.clone().max_column_width(max_cell - 1);
    assert!(
        capped_wrap
            .widths(None, &headings, &rows, &spans, None)
            .expect("max wrap")
            .0
            .is_none(),
        "max_column_width exceeded falls back to rebuild"
    );
    let with_min = table.clone().min_width(0, 20);
    assert!(
        with_min
            .widths(None, &headings, &rows, &spans, None)
            .expect("min width")
            .0
            .is_none(),
        "min_widths falls back to rebuild"
    );
    let mut spanned = Table::titled("Title", ["A", "B"]).max_column_width(40);
    spanned.row(["x", "y"]);
    let sp_headings: Vec<Cow<'_, str>> = spanned.headings.iter().map(|s| shown(s)).collect();
    let sp_rows: Vec<Vec<Cow<'_, str>>> = spanned
        .rows
        .iter()
        .map(|r| r.iter().map(|c| shown(&c.text)).collect())
        .collect();
    assert!(
        spanned
            .widths(
                spanned.title.as_deref(),
                &sp_headings,
                &sp_rows,
                &spanned.spans(),
                None
            )
            .expect("spanned")
            .0
            .is_none(),
        "spans with max_column_width falls back to rebuild"
    );
}
