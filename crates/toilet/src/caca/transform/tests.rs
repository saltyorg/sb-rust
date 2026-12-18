use super::*;

fn canvas(rows: &[&str]) -> Canvas {
    let w = i32::try_from(rows[0].chars().count()).unwrap();
    let mut cv = Canvas::new(w, i32::try_from(rows.len()).unwrap()).unwrap();
    for (y, row) in (0..).zip(rows) {
        for (x, c) in (0..).zip(row.chars()) {
            cv.put_char(x, y, u32::from(c));
        }
    }
    cv
}

fn rows(cv: &Canvas) -> Vec<String> {
    (0..cv.height())
        .map(|y| {
            (0..cv.width())
                .map(|x| char::from_u32(cv.get_char(x, y)).unwrap_or('#'))
                .collect()
        })
        .collect()
}

/// A turn is refused when the turned canvas is past the limit
/// (`within_limit`), its row's width included: a canvas with no
/// columns and the limit's rows would turn into rows twice the
/// limit wide.
#[test]
fn a_turn_past_the_limit_is_refused_even_with_no_cells() {
    let rows = i32::try_from(super::super::MAX_CELLS).expect("fits");
    for turn in [rotate_left, rotate_right] {
        let mut cv = Canvas::new(0, rows).expect("within the limit");
        assert_eq!(turn(&mut cv), Err(TooLarge));
        assert_eq!((cv.width(), cv.height()), (0, rows), "unchanged");
    }
    // Half the limit's rows turn into rows the limit wide: allowed.
    let mut cv = Canvas::new(0, rows / 2).expect("within the limit");
    assert_eq!(rotate_left(&mut cv), Ok(()));
    assert_eq!((cv.width(), cv.height()), (rows, 0));
}

#[test]
fn flip_mirrors_characters() {
    let mut cv = canvas(&["(b/"]);
    flip(&mut cv);
    assert_eq!(rows(&cv), ["\\d)"]);
}

#[test]
fn flop_turns_rows_over() {
    let mut cv = canvas(&["/", "M"]);
    flop(&mut cv);
    assert_eq!(rows(&cv), ["W", "\\"]);
}

#[test]
fn a_half_turn_turns_characters() {
    let mut cv = canvas(&["(a", "b)"]);
    rotate_180(&mut cv);
    assert_eq!(rows(&cv)[0], "(q");
}

#[test]
fn quarter_turns_change_the_size() {
    let mut cv = canvas(&["abc"]);
    rotate_left(&mut cv).unwrap();
    assert_eq!((cv.width(), cv.height()), (2, 2));
    let mut cv = canvas(&["abc", "def"]);
    rotate_right(&mut cv).unwrap();
    assert_eq!((cv.width(), cv.height()), (4, 2));
}
