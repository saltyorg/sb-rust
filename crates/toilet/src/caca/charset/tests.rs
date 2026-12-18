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
