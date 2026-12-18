use super::*;
use crate::reflow::Screen;

/// indicatif's line and its padding: the line, an erase, and a line
/// end before the next; the last row keeps the cursor after its text.
#[test]
fn padding_becomes_an_erase_and_a_line_end() {
    let screen = Screen::new(10);
    let rows = Rows::new(screen.clone());
    assert_eq!(rows.width(), 10);
    for line in ["one", "", "ten chars!"] {
        rows.write_str(line).expect("line");
        rows.write_str(&" ".repeat(10 - line.len()))
            .expect("padding");
    }
    rows.write_str("x").expect("more");
    screen.resize(20);
    assert_eq!(screen.rows(), ["one", "", "ten chars!", "x"]);
}

/// The bytes written to it, on a screen 10 columns wide.
#[derive(Debug, Default)]
struct Bytes(Mutex<String>);

impl Bytes {
    fn take(&self) -> String {
        std::mem::take(&mut self.0.lock().expect("bytes"))
    }

    fn push(&self, s: &str) {
        self.0.lock().expect("bytes").push_str(s);
    }
}

impl TermLike for Bytes {
    fn width(&self) -> u16 {
        10
    }
    fn move_cursor_up(&self, n: usize) -> io::Result<()> {
        self.push(&format!("<up {n}>"));
        Ok(())
    }
    fn move_cursor_down(&self, n: usize) -> io::Result<()> {
        self.push(&format!("<down {n}>"));
        Ok(())
    }
    fn move_cursor_right(&self, n: usize) -> io::Result<()> {
        self.push(&format!("<right {n}>"));
        Ok(())
    }
    fn move_cursor_left(&self, n: usize) -> io::Result<()> {
        self.push(&format!("<left {n}>"));
        Ok(())
    }
    fn write_line(&self, s: &str) -> io::Result<()> {
        self.push(&format!("{s}\n"));
        Ok(())
    }
    fn write_str(&self, s: &str) -> io::Result<()> {
        self.push(s);
        Ok(())
    }
    fn clear_line(&self) -> io::Result<()> {
        self.push("<clear>");
        Ok(())
    }
    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
}

/// A line as wide as the screen gets no erase: the cursor stays on
/// its last column, the wrap pending, and an erase there would take
/// that column's character with it (xterm's and VTE's way; tmux and
/// vt100 keep it, so the screen can't show it). The line end that
/// starts the next line is all it needs.
#[test]
fn a_full_width_line_is_not_erased() {
    let rows = Rows::new(Bytes::default());
    rows.width();
    rows.write_str("ten chars!").expect("line");
    rows.write_str("").expect("no padding");
    rows.write_str("next").expect("next");
    rows.write_str(&" ".repeat(6)).expect("padding");
    assert_eq!(rows.term.take(), "ten chars!\r\nnext\x1b[K");
}

/// indicatif's draw of `lines` on `rows`, as `draw_to_term` makes it:
/// up over the last draw's `up + 1` lines, each line and its padding.
fn draw(rows: &Rows<Screen>, up: usize, lines: &[&str]) {
    rows.move_cursor_up(up).expect("up");
    rows.write_str("\r").expect("cr");
    let width = usize::from(rows.width());
    for line in lines {
        rows.write_str(line).expect("line");
        rows.write_str(&" ".repeat(width - line.len()))
            .expect("padding");
    }
    rows.flush().expect("flush");
}

/// Narrowed, the next draw moves up over the rows the last one's
/// lines were rewrapped onto too, and clears them before it draws;
/// widened, it moves up one row a line, as indicatif counts.
#[test]
fn a_draw_after_a_narrowing_covers_the_rewrapped_rows() {
    let screen = Screen::new(40);
    screen.write("above\n");
    let rows = Rows::new(screen.clone());
    draw(
        &rows,
        0,
        &["a line thirty columns wide....", "two", "three"],
    );
    screen.resize(12);
    draw(&rows, 2, &["one", "two"]);
    assert_eq!(screen.rows(), ["above", "one", "two"]);
    screen.resize(30);
    draw(&rows, 1, &["one", "two", "three"]);
    assert_eq!(screen.rows(), ["above", "one", "two", "three"]);
}

/// A call on the recorder through `Rows`.
type Op = fn(&Rows<Bytes>) -> io::Result<()>;

/// The cursor's other moves, a whole line and a cleared row pass
/// through as they are, and each ends the row written here: the next
/// text starts where the cursor is, with no line end before it.
#[test]
fn moves_and_whole_lines_pass_through() {
    let rows = Rows::new(Bytes::default());
    assert_eq!(rows.width(), 10);
    assert_eq!(rows.height(), 20);
    let ops: [(&str, Op); 5] = [
        ("<down 1>", |rows| rows.move_cursor_down(1)),
        ("<right 2>", |rows| rows.move_cursor_right(2)),
        ("<left 3>", |rows| rows.move_cursor_left(3)),
        ("whole\n", |rows| rows.write_line("whole")),
        ("<clear>", TermLike::clear_line),
    ];
    for (written, op) in ops {
        rows.write_str("ten chars!").expect("line");
        rows.write_str("").expect("no padding");
        op(&rows).expect("op");
        rows.write_str("x").expect("x");
        rows.flush().expect("flush");
        assert_eq!(rows.term.take(), format!("ten chars!{written}x"));
        rows.moved();
    }
}

/// Spaces that don't end the row are text; after a cursor move the
/// next text starts where the cursor is.
#[test]
fn other_spaces_and_moves_are_kept() {
    let screen = Screen::new(10);
    let rows = Rows::new(screen.clone());
    rows.width();
    rows.write_str("a").expect("a");
    rows.write_str("  ").expect("spaces");
    rows.write_str("b").expect("b");
    rows.write_str(&" ".repeat(6)).expect("padding");
    rows.move_cursor_up(0).expect("up");
    rows.write_str("\r").expect("cr");
    rows.write_str("c").expect("c");
    assert_eq!(screen.rows(), ["c  b"]);
}
