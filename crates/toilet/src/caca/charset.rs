//! libcaca 0.99.beta20's `caca/charset.c` (Copyright Sam Hocevar,
//! WTFPL-2): UTF-8 and UTF-32 as libcaca converts them, without
//! validation, its own fullwidth ranges, and CP437.

use super::tables::{CP437_LOOKUP1, CP437_LOOKUP2};

/// `trailing[]`: how many bytes follow a lead byte.
fn trailing(lead: u8) -> usize {
    match lead {
        0..0xc0 => 0,
        0xc0..0xe0 => 1,
        0xe0..0xf0 => 2,
        0xf0..0xf8 => 3,
        0xf8..0xfc => 4,
        _ => 5,
    }
}

/// `offsets[]`: what the lead bytes' marks add up to, per length.
const OFFSETS: [u32; 6] = [
    0x0000_0000,
    0x0000_3080,
    0x000e_2080,
    0x03c8_2080,
    0xfa08_2080,
    0x8208_2080,
];

/// `caca_utf8_to_utf32`: the character at the start of `s` and how many
/// bytes it took, or `(0, 0)` when a NUL (or the end of `s`, which the
/// callers pad with one) comes first. Continuation bytes aren't checked,
/// as upstream doesn't check them.
pub(crate) fn utf8_to_utf32(s: &[u8]) -> (u32, usize) {
    let todo = trailing(s.first().copied().unwrap_or(0));
    let mut ret: u32 = 0;
    for i in 0..=todo {
        let byte = s.get(i).copied().unwrap_or(0);
        if byte == 0 {
            return (0, 0);
        }
        // The shift is at most 30, inside a u32: bits above it fall away,
        // as in C's uint32_t.
        let shift = u32::try_from(6 * (todo - i)).unwrap_or(0);
        ret = ret.wrapping_add(u32::from(byte) << shift);
    }
    (ret.wrapping_sub(OFFSETS[todo]), todo + 1)
}

/// `caca_utf32_to_utf8`: any value in at most four bytes, a code point
/// past U+10FFFF or a surrogate included, as upstream writes it.
pub(crate) fn utf32_to_utf8(out: &mut Vec<u8>, ch: u32) {
    const MARK: [u32; 5] = [0x00, 0x00, 0xc0, 0xe0, 0xf0];
    if ch < 0x80 {
        out.push(low_byte(ch));
        return;
    }
    let bytes = if ch < 0x800 {
        2
    } else if ch < 0x1_0000 {
        3
    } else {
        4
    };
    let mut buf = [0u8; 4];
    let mut rest = ch;
    for cell in buf[1..bytes].iter_mut().rev() {
        *cell = low_byte((rest | 0x80) & 0xbf);
        rest >>= 6;
    }
    buf[0] = low_byte(rest | MARK[bytes]);
    out.extend_from_slice(&buf[..bytes]);
}

/// The low eight bits, as C's assignment of a `uint32_t` to a `char`.
pub(crate) fn low_byte(value: u32) -> u8 {
    value.to_le_bytes()[0]
}

/// `caca_utf32_is_fullwidth`: libcaca's own ranges, not Unicode's East
/// Asian Width; toilet's output follows these.
pub(crate) fn is_fullwidth(ch: u32) -> bool {
    matches!(
        ch,
        0x2e80..0xa700
            | 0xac00..0xd800
            | 0xf900..0xfb00
            | 0xfe20..0xfe70
            | 0xff00..0xff61
            | 0xffe0..0xffe8
            | 0x2_0000..0xe_0000
    )
}

/// `caca_utf32_to_cp437`: the CP437 byte, `?` for anything else.
pub(crate) fn utf32_to_cp437(ch: u32) -> u8 {
    if ch < 0x20 {
        return b'?';
    }
    if ch < 0x80 {
        return low_byte(ch);
    }
    // The tables' indices fit a byte: 31 and 129 entries.
    if let Some(i) = CP437_LOOKUP1.iter().position(|&c| c == ch) {
        return u8::try_from(0x01 + i).unwrap_or(b'?');
    }
    if let Some(i) = CP437_LOOKUP2.iter().position(|&c| c == ch) {
        return u8::try_from(0x7f + i).unwrap_or(b'?');
    }
    b'?'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_decodes_without_validation() {
        assert_eq!(utf8_to_utf32("é".as_bytes()), (0xe9, 2));
        assert_eq!(utf8_to_utf32("日".as_bytes()), (0x65e5, 3));
        assert_eq!(utf8_to_utf32("🙂".as_bytes()), (0x1_f642, 4));
        // A lead byte with a missing continuation: the end reads as NUL.
        assert_eq!(utf8_to_utf32(&[0xc3]), (0, 0));
        // A continuation byte that isn't one is taken anyway.
        assert_eq!(utf8_to_utf32(&[0xc3, 0x41]).1, 2);
        assert_eq!(utf8_to_utf32(&[]), (0, 0));
    }

    #[test]
    fn utf8_encodes_any_value_in_four_bytes() {
        let mut out = Vec::new();
        for ch in [0x41, 0xe9, 0x65e5, 0x1_f642, 0xd800, 0x11_0000] {
            utf32_to_utf8(&mut out, ch);
        }
        assert_eq!(
            out,
            [
                0x41, 0xc3, 0xa9, 0xe6, 0x97, 0xa5, 0xf0, 0x9f, 0x99, 0x82, 0xed, 0xa0, 0x80, 0xf4,
                0x90, 0x80, 0x80
            ]
        );
    }

    #[test]
    fn fullwidth_is_libcacas_ranges() {
        assert!(!is_fullwidth(u32::from('A')));
        assert!(is_fullwidth(0x65e5));
        assert!(!is_fullwidth(0x1_f642));
        assert!(is_fullwidth(0x2_0000));
        assert!(!is_fullwidth(0xe_0000));
    }

    #[test]
    fn cp437_maps_both_tables() {
        assert_eq!(utf32_to_cp437(0x263a), 0x01);
        assert_eq!(utf32_to_cp437(0x2302), 0x7f);
        assert_eq!(utf32_to_cp437(0x2500), 0xc4);
        assert_eq!(utf32_to_cp437(0x1f), b'?');
        assert_eq!(utf32_to_cp437(0x65e5), b'?');
    }
}
