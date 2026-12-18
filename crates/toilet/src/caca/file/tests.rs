use std::io::Write as _;

use super::*;

fn all_lines(mut lines: Lines) -> (Vec<Vec<u8>>, bool) {
    let mut out = Vec::new();
    while let Some(line) = lines.gets() {
        out.push(line.to_vec());
    }
    (out, lines.eof())
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

/// A ZIP archive's local header (with an extra field) and the entry's
/// raw DEFLATE data, as libcaca reads it (no central directory needed).
fn zip(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    let body = enc.finish().unwrap();
    let mut out = b"PK\x03\x04".to_vec();
    out.extend_from_slice(&[0; 22]);
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(b"f.tx!");
    out.extend_from_slice(&body);
    out
}

/// A ZIP archive's local header recording `size` as the entry's
/// uncompressed size, and with `zip64` a ZIP64 extra field recording
/// that, then the entry's raw DEFLATE data.
fn zip_recording(data: &[u8], size: u32, zip64: Option<u64>) -> Vec<u8> {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    let body = enc.finish().unwrap();
    let mut extra = Vec::new();
    if let Some(size) = zip64 {
        extra.extend_from_slice(&1u16.to_le_bytes());
        extra.extend_from_slice(&16u16.to_le_bytes());
        extra.extend_from_slice(&size.to_le_bytes());
        extra.extend_from_slice(&0u64.to_le_bytes());
    }
    let mut out = b"PK\x03\x04".to_vec();
    out.extend_from_slice(&[0; 18]);
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&u16::try_from(extra.len()).unwrap().to_le_bytes());
    out.push(b'f');
    out.extend_from_slice(&extra);
    out.extend_from_slice(&body);
    out
}

/// The size an archive records sizes the inflated text's buffer, once
/// when it is right; whatever it says, the text is the same.
#[test]
fn the_recorded_size_sizes_the_inflated_buffer() {
    let text = b"line\n".repeat(300);
    let n = text.len();
    let gz = decode(&gzip(&text)).unwrap();
    assert_eq!((&gz.data, gz.data.capacity()), (&text, n));
    let recorded = u32::try_from(n).unwrap();
    for (size, zip64, exact) in [
        (recorded, None, true),
        (0xffff_ffff, Some(u64::try_from(n).unwrap()), true),
        (0, None, false),
        (7, None, false),
        (0xffff_ffff, None, false),
        (recorded, Some(7), true),
    ] {
        let lines = decode(&zip_recording(&text, size, zip64)).unwrap();
        assert_eq!(lines.data, text);
        assert_eq!(lines.data.capacity() == n, exact, "{size} {zip64:?}");
    }
}

#[test]
fn plain_lines_keep_their_breaks() {
    let (lines, eof) = all_lines(decode(b"a\nb\n").unwrap());
    assert_eq!(lines, [b"a\n".to_vec(), b"b\n".to_vec()]);
    assert!(eof);
    let (lines, _) = all_lines(decode(b"a\0b\nc").unwrap());
    assert_eq!(lines, [b"a".to_vec(), b"c".to_vec()]);
}

#[test]
fn eof_comes_with_a_last_line_without_its_break() {
    let mut lines = decode(b"a\nb").unwrap();
    lines.gets();
    assert!(!lines.eof());
    lines.gets();
    assert!(lines.eof());
}

/// A last line that fills gzgets' buffer leaves eof unset, as one with
/// its break does; the read past it sets it.
#[test]
fn a_last_line_filling_the_buffer_leaves_eof_unset() {
    let mut lines = decode(&[b'x'; 2047]).unwrap();
    assert_eq!(lines.gets().unwrap().len(), 2047);
    assert!(!lines.eof());
    assert!(lines.gets().is_none());
    assert!(lines.eof());
}

#[test]
fn a_last_line_with_its_break_leaves_eof_unset() {
    let mut lines = decode(b"a\n").unwrap();
    assert_eq!(lines.gets().unwrap(), b"a\n");
    assert!(!lines.eof());
    assert!(lines.gets().is_none());
}

#[test]
fn gzip_and_its_members_are_inflated() {
    let mut two = gzip(b"a\n");
    two.extend(gzip(b"b\n"));
    let (lines, _) = all_lines(decode(&two).unwrap());
    assert_eq!(lines, [b"a\n".to_vec(), b"b\n".to_vec()]);
}

#[test]
fn a_zip_entry_is_inflated_past_its_header() {
    let mut lines = decode(&zip(b"x\ny\n")).unwrap();
    assert_eq!(lines.gets().unwrap(), b"x\n");
    assert!(!lines.eof());
    assert_eq!(lines.gets().unwrap(), b"y\n");
    assert!(lines.eof());
}

#[test]
fn a_truncated_zip_gives_what_inflated_and_no_eof() {
    let mut data = zip(&b"line\n".repeat(400));
    data.truncate(data.len() - 4);
    let (lines, eof) = all_lines(decode(&data).unwrap());
    assert!(!eof);
    assert!(lines.len() < 400);
}

#[test]
fn long_lines_split_at_upstreams_sizes() {
    let (lines, _) = all_lines(decode(&[b'x'; 5000]).unwrap());
    assert_eq!(
        lines.iter().map(Vec::len).collect::<Vec<_>>(),
        [2047, 2047, 906]
    );
}

#[test]
fn an_inflation_past_the_cap_is_refused() {
    let big = vec![b'a'; usize::try_from(MAX_INFLATED_BYTES).unwrap() + 1];
    assert!(decode(&gzip(&big)).is_err());
}

#[test]
fn an_inflation_to_the_cap_is_kept() {
    let full = vec![b'a'; usize::try_from(MAX_INFLATED_BYTES).unwrap()];
    assert!(decode(&gzip(&full)).is_ok());
}

#[test]
fn a_file_of_the_caps_size_opens() {
    let dir = tempfile::tempdir().unwrap();
    let full = dir.path().join("full");
    std::fs::write(&full, vec![b'a'; usize::try_from(MAX_FILE_BYTES).unwrap()]).unwrap();
    assert!(matches!(open(&full), Some(Opened::Lines(_))));
}

#[test]
fn files_that_arent_regular_or_too_large_open_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    assert!(open(&dir.path().join("missing")).is_none());
    assert!(matches!(open(dir.path()), Some(Opened::Unreadable(_))));
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    assert!(
        matches!(open(&fifo), Some(Opened::Unreadable(why)) if why.ends_with("not a regular file"))
    );
    let big = dir.path().join("big");
    std::fs::write(
        &big,
        vec![b'a'; usize::try_from(MAX_FILE_BYTES).unwrap() + 1],
    )
    .unwrap();
    assert!(matches!(open(&big), Some(Opened::Unreadable(_))));
    let small = dir.path().join("small");
    std::fs::write(&small, b"x\n").unwrap();
    assert!(matches!(open(&small), Some(Opened::Lines(_))));
}
