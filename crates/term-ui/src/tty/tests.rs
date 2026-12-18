use super::*;

/// A write a signal interrupted (`EINTR`) is made again, so the
/// cursor is shown whole.
#[test]
fn an_interrupted_write_is_made_again() {
    let mut calls = 0;
    let mut written = Vec::new();
    write_all_with(SHOW_CURSOR, |bytes| {
        calls += 1;
        match calls {
            1 | 3 => Err(rustix::io::Errno::INTR),
            2 => {
                written.extend_from_slice(&bytes[..2]);
                Ok(2)
            }
            _ => {
                written.extend_from_slice(bytes);
                Ok(bytes.len())
            }
        }
    });
    assert_eq!(written, SHOW_CURSOR);
}

/// Any other error gives up.
#[test]
fn a_failed_write_gives_up() {
    let mut calls = 0;
    write_all_with(SHOW_CURSOR, |_| {
        calls += 1;
        Err(rustix::io::Errno::IO)
    });
    assert_eq!(calls, 1);
}
