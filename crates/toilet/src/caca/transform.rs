//! libcaca 0.99.beta20's transforms, `caca/transform.c` (Copyright Sam
//! Hocevar, WTFPL-2): flip, flop, the half turn and the quarter turns,
//! each character swapped for its mirrored or turned look-alike from
//! upstream's tables.

use super::tables::{
    FLIPCHAR_NOFLIP, FLIPCHAR_PAIRS, FLOPCHAR_NOFLOP, FLOPCHAR_PAIRS, LEFTRIGHT2X2, LEFTRIGHT2X4,
    ROTATECHAR_NOROTATE, ROTATECHAR_PAIRS,
};
use super::{Canvas, MAGIC_FULLWIDTH, TooLarge};

/// The entries of a zero-terminated table, up to the zero.
fn until_zero(table: &[u32]) -> &[u32] {
    let end = table.iter().position(|&c| c == 0).unwrap_or(table.len());
    &table[..end]
}

/// `flipchar`, `flopchar`, `rotatechar`: kept if listed as unchanged, else
/// its pair's other half, else itself.
fn mapped(ch: u32, same: &[u32], pairs: &[u32]) -> u32 {
    if until_zero(same).contains(&ch) {
        return ch;
    }
    until_zero(pairs)
        .iter()
        .position(|&c| c == ch)
        .map_or(ch, |i| pairs[i ^ 1])
}

fn flipchar(ch: u32) -> u32 {
    mapped(ch, &FLIPCHAR_NOFLIP, &FLIPCHAR_PAIRS)
}

fn flopchar(ch: u32) -> u32 {
    mapped(ch, &FLOPCHAR_NOFLOP, &FLOPCHAR_PAIRS)
}

fn rotatechar(ch: u32) -> u32 {
    mapped(ch, &ROTATECHAR_NOROTATE, &ROTATECHAR_PAIRS)
}

/// After a row is reversed, a fullwidth character's halves are swapped
/// back into place (the loop of `caca_flip` and `caca_rotate_180`).
fn fix_fullwidth(row: &mut [u32]) {
    let mut i = 0;
    while i + 1 < row.len() {
        if row[i] == MAGIC_FULLWIDTH {
            row[i] = row[i + 1];
            row[i + 1] = MAGIC_FULLWIDTH;
            i += 1;
        }
        i += 1;
    }
}

fn row_len(cv: &Canvas) -> usize {
    usize::try_from(cv.width()).unwrap_or(0)
}

/// `caca_flip`: each row mirrored left to right.
pub(crate) fn flip(cv: &mut Canvas) {
    let w = row_len(cv);
    if w == 0 {
        return;
    }
    let (chars, attrs) = cv.cells_mut();
    for (crow, arow) in chars.chunks_mut(w).zip(attrs.chunks_mut(w)) {
        arow.reverse();
        crow.reverse();
        for ch in crow.iter_mut() {
            *ch = flipchar(*ch);
        }
        fix_fullwidth(crow);
    }
}

/// `caca_flop`: each column mirrored top to bottom.
pub(crate) fn flop(cv: &mut Canvas) {
    let (w, h) = (row_len(cv), usize::try_from(cv.height()).unwrap_or(0));
    let (chars, attrs) = cv.cells_mut();
    for x in 0..w {
        let (mut top, mut bottom) = (0, h);
        while top + 1 < bottom {
            bottom -= 1;
            let (t, b) = (top * w + x, bottom * w + x);
            attrs.swap(t, b);
            let (ct, cb) = (chars[t], chars[b]);
            chars[t] = flopchar(cb);
            chars[b] = flopchar(ct);
            top += 1;
        }
        if top + 1 == bottom {
            let t = top * w + x;
            chars[t] = flopchar(chars[t]);
        }
    }
}

/// `caca_rotate_180`.
pub(crate) fn rotate_180(cv: &mut Canvas) {
    let w = row_len(cv);
    let (chars, attrs) = cv.cells_mut();
    if chars.is_empty() {
        return;
    }
    attrs.reverse();
    chars.reverse();
    for ch in chars.iter_mut() {
        *ch = rotatechar(*ch);
    }
    if w > 0 {
        for row in chars.chunks_mut(w) {
            fix_fullwidth(row);
        }
    }
}

/// `leftpair` (`step` 1) and `rightpair` (`step` -1).
fn turn_pair_tables(pair: &mut [u32; 2], step: isize) {
    let step2 = |i: usize, group: usize| {
        let base = i & !(group - 1);
        let next = i.wrapping_add_signed(2 * step) & (group - 1);
        base | next
    };
    let x2 = until_zero(&LEFTRIGHT2X2);
    for i in (0..x2.len().saturating_sub(1)).step_by(2) {
        if pair[0] == LEFTRIGHT2X2[i] && pair[1] == LEFTRIGHT2X2[i + 1] {
            let j = step2(i, 4);
            *pair = [LEFTRIGHT2X2[j], LEFTRIGHT2X2[j + 1]];
            return;
        }
    }
    let x4 = until_zero(&LEFTRIGHT2X4);
    for i in (0..x4.len().saturating_sub(1)).step_by(2) {
        if pair[0] == LEFTRIGHT2X4[i] && pair[1] == LEFTRIGHT2X4[i + 1] {
            let j = step2(i, 8);
            *pair = [LEFTRIGHT2X4[j], LEFTRIGHT2X4[j + 1]];
            return;
        }
    }
}

/// `caca_rotate_left` (`step` 1) and `caca_rotate_right` (`step` -1):
/// each pair of cells becomes one cell pair of the turned canvas, which is
/// twice the height wide and half the width (rounded up) high.
fn rotate(cv: &mut Canvas, step: isize) -> Result<(), TooLarge> {
    let (width, height) = (cv.width(), cv.height());
    let w2 = (width + 1) / 2;
    let h2 = height;
    let new_w = height.checked_mul(2).ok_or(TooLarge)?;
    let (Ok(columns), Ok(rows)) = (usize::try_from(new_w), usize::try_from(w2)) else {
        return Err(TooLarge);
    };
    // The turned canvas within the limit as `Canvas::resize` checks it,
    // its row's width included when it has no rows.
    if !super::within_limit(columns, rows) {
        return Err(TooLarge);
    }
    let cells = columns * rows;
    let mut chars = vec![u32::from(b' '); cells];
    let mut attrs = vec![0; cells];
    for y in 0..h2 {
        for x in 0..w2 {
            let mut pair = [cv.get_char(x * 2, y), u32::from(b' ')];
            let mut left_attr = cv.get_attr(x * 2, y);
            let mut right_attr = left_attr;
            if !((width & 1) != 0 && x == w2 - 1) {
                pair[1] = cv.get_char(x * 2 + 1, y);
                right_attr = cv.get_attr(x * 2 + 1, y);
            }
            if pair[0] == u32::from(b' ') {
                left_attr = right_attr;
            } else if pair[1] == u32::from(b' ') {
                right_attr = left_attr;
            }
            turn_pair_tables(&mut pair, step);
            let cell = if step > 0 {
                h2 * (w2 - 1 - x) + y
            } else {
                h2 * x + h2 - 1 - y
            };
            let Ok(cell) = usize::try_from(cell * 2) else {
                continue;
            };
            chars[cell] = pair[0];
            attrs[cell] = left_attr;
            chars[cell + 1] = pair[1];
            attrs[cell + 1] = right_attr;
        }
    }
    let (cx, cy) = cv.cursor;
    let (hx, hy) = cv.handle();
    let (cursor, handle) = if step > 0 {
        (
            (cy * 2, (width - 1 - cx) / 2),
            (hy * 2, (width - 1 - hx) / 2),
        )
    } else {
        (
            ((height - 1 - cy) * 2, cx / 2),
            ((height - 1 - hy) * 2, hx / 2),
        )
    };
    cv.replace(new_w, w2, chars, attrs, cursor, handle);
    Ok(())
}

/// `caca_rotate_left`.
pub(crate) fn rotate_left(cv: &mut Canvas) -> Result<(), TooLarge> {
    rotate(cv, 1)
}

/// `caca_rotate_right`.
pub(crate) fn rotate_right(cv: &mut Canvas) -> Result<(), TooLarge> {
    rotate(cv, -1)
}

#[cfg(test)]
mod tests {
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
}
