use super::*;

/// lookup3.c's own self-test (driver5): `hashlittle2("", 0, &c=0, &b=0)`
/// gives c = b = 0xdeadbeef, and "Four score and seven years ago"
/// with both seeds 0 gives c = 0x17770551, b = 0xce7226e6.
#[test]
fn lookup3_reference_vectors() {
    assert_eq!(jenkins64(b""), 0xdead_beef_dead_beef);
    assert_eq!(
        jenkins64(b"Four score and seven years ago"),
        (0x1777_0551_u64 << 32) | 0xce72_26e6
    );
}

/// New in the crate: `SipHash-2-4`'s reference vector (Aumasson and
/// Bernstein, "`SipHash`: a fast short-input PRF", appendix A): key
/// `00 01 .. 0f` and the 15-byte message `00 01 .. 0e` give
/// `0xa129ca6149be45e5`.
#[test]
fn siphash24_reference_vector() {
    let key: [u8; 16] = std::array::from_fn(|i| u8::try_from(i).expect("small"));
    let message: Vec<u8> = (0..15).collect();
    assert_eq!(keyed(&key, &message), 0xa129_ca61_49be_45e5);
}
