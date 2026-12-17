//! The box: its sides assembled from the design's shapes, the text
//! centred inside.
//!
//! Ported from boxes 2.3.2's `src/generate.c`, `src/shape.c` and
//! `adjust_size_and_padding` in `src/boxes.c` (Copyright (c) 1999-2026
//! Thomas Jensen and the boxes contributors, GPL-3.0-only), for `-a hc`
//! (no vertical alignment, no justification), `-p h<n>` and `-t 8e`.

use crate::input::Input;
use crate::parser::{BBOT, BLEF, BRIG, BTOP, Design, NE, NW, SE, SIDES, SW, Shape};
use crate::text::BxStr;

/// sb's limit on the box (boxes spec, "Limits"): its output, as sb-exec
/// kept boxes' stdout.
pub(crate) const MAX_OUTPUT: usize = 1024 * 1024;
/// The cells sb assembles before it writes a line: a box past them would
/// pass the output's limit unless its blank sides were cut.
const MAX_CELLS: usize = 16 * 1024 * 1024;

/// The box is over sb's limits.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TooLarge;

/// One side of the box (`sentry_t` in `thebox[]`): its lines.
struct Side<'d> {
    lines: Vec<Vec<&'d BxStr>>,
    width: usize,
    height: usize,
}

/// A shape's width or height, by direction.
fn size(s: &Shape, vertical: bool) -> usize {
    if vertical { s.height } else { s.width }
}

/// generate.c: `horiz_precalc` (`vertical` false: the top and bottom
/// sides' widths) and `vert_precalc` (true: the left and right sides'
/// heights): how much of each middle shape the two opposite sides take,
/// so both come out equal and at least `target`.
fn precalc(
    sh: &[Shape; 16],
    sides: [&[usize; 5]; 2],
    target: usize,
    vertical: bool,
) -> Result<([[usize; 3]; 2], usize), TooLarge> {
    let count = |side: &[usize; 5]| (1..4).filter(|&i| !sh[side[i]].is_empty()).count();
    let numsh = [count(sides[0]), count(sides[1])];
    let mut iltf = [[0usize; 3]; 2];
    let mut w = [0usize; 2];
    let mut toggle = [1usize; 2];
    loop {
        // The side that's behind; the first (top, left) on a tie.
        let k = usize::from(w[0] > w[1]);
        let other = w[1 - k];
        let seite = sides[k];
        let add = |i: usize, iltf: &mut [usize; 3], w: &mut usize| {
            let n = size(&sh[seite[i]], vertical);
            iltf[i - 1] += n;
            *w += n;
        };
        let grow =
            |iltf: &[usize; 3], w: usize, i: usize| iltf[i - 1] == 0 || w < target || w != other;
        match numsh[k] {
            1 => {
                if let Some(i) = (1..4).find(|&i| !sh[seite[i]].is_empty())
                    && grow(&iltf[k], w[k], i)
                {
                    add(i, &mut iltf[k], &mut w[k]);
                }
            }
            2 => {
                let fixed = (1..4).find(|&i| {
                    !sh[seite[i]].is_empty() && !sh[seite[i]].elastic && iltf[k][i - 1] == 0
                });
                if let Some(i) = fixed {
                    add(i, &mut iltf[k], &mut w[k]);
                }
                if let Some(i) = (1..4).find(|&i| !sh[seite[i]].is_empty() && sh[seite[i]].elastic)
                    && grow(&iltf[k], w[k], i)
                {
                    add(i, &mut iltf[k], &mut w[k]);
                }
            }
            _ => {
                for i in 1..4 {
                    if !sh[seite[i]].elastic && iltf[k][i - 1] == 0 {
                        add(i, &mut iltf[k], &mut w[k]);
                    }
                }
                let i = if sh[seite[1]].elastic && sh[seite[3]].elastic {
                    let t = toggle[k];
                    toggle[k] = if t == 1 { 3 } else { 1 };
                    Some(t)
                } else {
                    (1..4).find(|&i| sh[seite[i]].elastic)
                };
                if let Some(i) = i.filter(|&i| grow(&iltf[k], w[k], i)) {
                    add(i, &mut iltf[k], &mut w[k]);
                }
            }
        }
        if w[0] == w[1] && w[0] >= target {
            return Ok((iltf, w[0]));
        }
        if w[k] > MAX_OUTPUT {
            return Err(TooLarge);
        }
    }
}

/// generate.c: `vert_assemble`: the top or bottom side, its middle
/// shapes side by side (the bottom one from SSW towards SSE).
fn vert_assemble<'d>(
    sh: &'d [Shape; 16],
    seite: &[usize; 5],
    mut iltf: [usize; 3],
    width: usize,
    height: usize,
) -> Side<'d> {
    let south = seite[0] == SE;
    let mut lines = vec![Vec::new(); height];
    let mut cshape: usize = if south { 2 } else { 0 };
    let mut j = 0;
    while j < width {
        while iltf[cshape] == 0 {
            cshape = if south { cshape - 1 } else { cshape + 1 };
        }
        let s = &sh[seite[cshape + 1]];
        for (line, out) in lines.iter_mut().enumerate() {
            out.push(&s.lines[line]);
        }
        iltf[cshape] -= s.width;
        j += s.width;
    }
    Side {
        lines,
        width,
        height,
    }
}

/// generate.c: `horiz_assemble`: the left or right side, its corners at
/// both ends, its middle shapes stacked (the left one from WNW down).
fn horiz_assemble<'d>(
    sh: &'d [Shape; 16],
    seite: &[usize; 5],
    mut iltf: [usize; 3],
    width: usize,
    height: usize,
) -> Side<'d> {
    let east = seite[0] == NE;
    let (ctop, cbot, mut cshape) = if east {
        (seite[0], seite[4], 0)
    } else {
        (seite[4], seite[0], 2)
    };
    let mut lines: Vec<Vec<&BxStr>> = vec![Vec::new(); height];
    for (j, l) in sh[ctop].lines.iter().enumerate() {
        lines[j] = vec![l];
    }
    let bottom = height - sh[cbot].height;
    for (j, l) in sh[cbot].lines.iter().enumerate() {
        lines[bottom + j] = vec![l];
    }
    let mut sc = 0;
    for line in lines.iter_mut().take(bottom).skip(sh[ctop].height) {
        while iltf[cshape] == 0 {
            cshape = if east { cshape + 1 } else { cshape - 1 };
            sc = 0;
        }
        let s = &sh[seite[cshape + 1]];
        if sc == s.height {
            sc = 0;
        }
        *line = vec![&s.lines[sc]];
        sc += 1;
        iltf[cshape] -= 1;
    }
    Side {
        lines,
        width,
        height,
    }
}

/// shape.c: `highest` and `widest` over a side's shapes.
fn largest(sh: &[Shape; 16], side: &[usize; 5], vertical: bool) -> usize {
    side.iter()
        .filter(|&&s| !sh[s].is_empty())
        .map(|&s| size(&sh[s], vertical))
        .max()
        .unwrap_or(0)
}

/// shape.c: `empty_side`: all its shapes blank.
fn empty_side(sh: &[Shape; 16], side: usize) -> bool {
    SIDES[side].iter().all(|&s| sh[s].is_deep_empty())
}

/// boxes.c: `adjust_size_and_padding` with `-p h<padding>`: the design's
/// least size grown to its padding and the text.
fn adjust_size(d: &Design, input: &Input, padding: [i64; 4]) -> (usize, usize) {
    let sh = &d.shape;
    let grow = |pad: i64, more: usize, min: usize| {
        if pad > 0 {
            let pad = usize::try_from(pad)
                .unwrap_or(usize::MAX)
                .saturating_add(more);
            min.max(pad)
        } else {
            min
        }
    };
    let rows = input.lines.len() + sh[NW].height + sh[SW].height;
    let cols = input.maxline + sh[NW].width + sh[NE].width;
    (
        grow(padding[BLEF] + padding[BRIG], cols, d.minwidth),
        grow(padding[BTOP] + padding[BBOT], rows, d.minheight),
    )
}

/// generate.c: `generate_box` and `output_box`: what boxes writes on
/// stdout for `-a hc -p h<padding>`.
///
/// # Errors
/// [`TooLarge`] past sb's limits on the box.
pub(crate) fn draw(
    d: &Design,
    input: &Input,
    padding: u16,
    colour: bool,
) -> Result<String, TooLarge> {
    let sh = &d.shape;
    let mut pad = d.padding;
    pad[BLEF] = i64::from(padding);
    pad[BRIG] = i64::from(padding);
    let (minwidth, minheight) = adjust_size(d, input, pad);
    let target_w = input.maxline.max(minwidth - sh[NW].width - sh[NE].width);
    let target_h = input
        .lines
        .len()
        .max(minheight - sh[SW].height - sh[NW].height);
    if target_w > MAX_OUTPUT || target_h > MAX_OUTPUT {
        return Err(TooLarge);
    }
    let ([tiltf, biltf], hspace) = precalc(sh, [&SIDES[BTOP], &SIDES[BBOT]], target_w, false)?;
    let ([liltf, riltf], vspace) = precalc(sh, [&SIDES[BLEF], &SIDES[BRIG]], target_h, true)?;
    let left_w = largest(sh, &SIDES[BLEF], false);
    let right_w = largest(sh, &SIDES[BRIG], false);
    let nol = vspace + sh[NE].height + sh[SE].height;
    let cells = (left_w + hspace + right_w + input.indent).saturating_mul(nol);
    if cells > MAX_CELLS {
        return Err(TooLarge);
    }
    let top = vert_assemble(
        sh,
        &SIDES[BTOP],
        tiltf,
        hspace,
        largest(sh, &SIDES[BTOP], true),
    );
    let bot = vert_assemble(
        sh,
        &SIDES[BBOT],
        biltf,
        hspace,
        largest(sh, &SIDES[BBOT], true),
    );
    let left = horiz_assemble(
        sh,
        &SIDES[BLEF],
        liltf,
        left_w,
        vspace + sh[NW].height + sh[SW].height,
    );
    let right = horiz_assemble(sh, &SIDES[BRIG], riltf, right_w, nol);
    output(d, input, &[top, right, bot, left], pad, colour)
}

/// A part of a row added to it, unless the row would pass the output's
/// limit: an escape sequence adds no columns, so the columns counted
/// before don't bound a row's characters (boxes spec, success criterion
/// 4: nothing is built past the limits).
fn extend(obuf: &mut Vec<char>, part: &[char]) -> Result<(), TooLarge> {
    if obuf.len() + part.len() > MAX_OUTPUT {
        return Err(TooLarge);
    }
    obuf.extend_from_slice(part);
    Ok(())
}

/// generate.c: `output_box`.
fn output(
    d: &Design,
    input: &Input,
    the_box: &[Side; 4],
    pad: [i64; 4],
    colour: bool,
) -> Result<String, TooLarge> {
    let [top, right, bot, left] = the_box;
    let sh = &d.shape;
    let p = |side: usize| usize::try_from(pad[side]).unwrap_or(0);
    let nol = right.height;
    let num_lines = input.lines.len();
    let indent = if d.indentmode == 'b' { input.indent } else { 0 };
    // valign unset: the empty lines all go below the text.
    let vfill = nol.saturating_sub(top.height + bot.height + num_lines + p(BTOP) + p(BBOT));
    let mut vfill1 = p(BTOP);
    let vfill2 = vfill + p(BBOT);
    let vfill = vfill + p(BTOP) + p(BBOT);
    let hfill = top.width - input.maxline;
    let (hpl, hpr) = if hfill == 1 {
        if p(BLEF) > p(BRIG) { (1, 0) } else { (0, 1) }
    } else {
        let h = hfill.saturating_sub(p(BLEF) + p(BRIG));
        (h / 2 + p(BLEF), h / 2 + p(BRIG) + h % 2)
    };
    let skip_start = if empty_side(sh, BTOP) {
        sh[NW].height
    } else {
        0
    };
    let skip_end = if empty_side(sh, BBOT) {
        sh[SW].height
    } else {
        0
    };
    let skip_left = empty_side(sh, BLEF);
    let mut out = String::new();
    for j in skip_start..nol - skip_end {
        let mut obuf: Vec<char> = vec![' '; indent];
        let parts = |obuf: &mut Vec<char>, line: &[&BxStr]| {
            line.iter().try_for_each(|l| extend(obuf, &l.mem))
        };
        if !skip_left {
            parts(&mut obuf, &left.lines[j])?;
        }
        if j < top.height {
            parts(&mut obuf, &top.lines[j])?;
        } else if vfill1 > 0 {
            obuf.extend(std::iter::repeat_n(' ', top.width));
            vfill1 -= 1;
        } else if j < nol - bot.height {
            let ti = j - top.height - (vfill - vfill2);
            if let Some(text) = input.lines.get(ti) {
                obuf.extend(std::iter::repeat_n(' ', hpl));
                extend(&mut obuf, &text.mem)?;
                obuf.extend(std::iter::repeat_n(
                    ' ',
                    hpr + input.maxline.saturating_sub(text.num_columns),
                ));
            } else {
                obuf.extend(std::iter::repeat_n(' ', top.width));
            }
        } else {
            parts(&mut obuf, &bot.lines[j - (nol - bot.height)])?;
        }
        parts(&mut obuf, &right.lines[j])?;
        // Every part was a string boxes accepted, so none is refused.
        BxStr::output_trimmed(obuf, colour, &mut out);
        if input.final_newline || j + 1 < nol - skip_end {
            out.push('\n');
        }
        if out.len() > MAX_OUTPUT {
            return Err(TooLarge);
        }
    }
    Ok(out)
}
