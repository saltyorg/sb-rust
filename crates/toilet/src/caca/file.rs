//! Font files as libcaca 0.99.beta20's `caca/file.c` reads them
//! (Copyright Sam Hocevar, WTFPL-2): plain, gzip (zlib's `gzopen`, which
//! reads a plain file as it is), or a ZIP archive whose first entry is
//! inflated from its local header; then line by line, as
//! `caca_file_gets` and `caca_file_eof` give them to the `FIGfont` parser.
//!
//! The file is opened without blocking and must be a regular file, and
//! both its size and what it inflates to are capped (toilet spec,
//! "Limits"): a FIFO, a device or a file over the caps opens but doesn't
//! parse, as a directory does upstream, so a login can't hang on one.

use std::io::Read as _;
use std::path::Path;

use rustix::fs::{FileType, Mode, OFlags};

/// The most bytes read from a font file.
pub(crate) const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// The most bytes a font file may inflate to.
pub(crate) const MAX_INFLATED_BYTES: u64 = 8 * 1024 * 1024;

/// A font file opened: its content as the parser reads it, or why it
/// can't be read (it opened, so the lookup stops at it, as upstream's).
#[derive(Debug)]
pub(crate) enum Opened {
    Lines(Lines),
    Unreadable(String),
}

/// `caca_file_open(path, "r")`: `None` when the file doesn't open (the
/// lookup tries the next name).
///
/// The path is checked to be a regular file before it is opened, so a
/// device's driver (a watchdog, a tape, a serial port) isn't opened unless
/// the path is swapped in between, and the descriptor is checked to be the
/// same regular file after.
pub(crate) fn open(path: &Path) -> Option<Opened> {
    let unreadable = |why: &str| Some(Opened::Unreadable(format!("{}: {why}", path.display())));
    // stat follows symbolic links, as the open does.
    let before = rustix::fs::stat(path).ok()?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return unreadable("not a regular file");
    }
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty()).ok()?;
    let stat = match rustix::fs::fstat(&fd) {
        Ok(stat) => stat,
        Err(errno) => return unreadable(&errno.to_string()),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || (stat.st_dev, stat.st_ino) != (before.st_dev, before.st_ino)
    {
        return unreadable("not a regular file");
    }
    // Room for the size fstat gave, within the cap: `take` hides it from
    // `read_to_end`.
    let size = u64::try_from(stat.st_size).unwrap_or(0).min(MAX_FILE_BYTES);
    let mut raw = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    if let Err(err) = std::fs::File::from(fd)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut raw)
    {
        return Some(Opened::Unreadable(format!("{}: {err}", path.display())));
    }
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Some(Opened::Unreadable(format!(
            "{}: larger than {MAX_FILE_BYTES} bytes",
            path.display()
        )));
    }
    Some(match decode(&raw) {
        Ok(lines) => Opened::Lines(lines),
        Err(why) => Opened::Unreadable(format!("{}: {why}", path.display())),
    })
}

/// The bytes as `gzread` gives them, then ZIP's first entry when they
/// start with a local file header.
pub(crate) fn decode(raw: &[u8]) -> Result<Lines, String> {
    let stream = if raw.starts_with(&[0x1f, 0x8b]) {
        // gzip's trailer holds the last member's size, which zlib doesn't
        // read: a size hint only.
        let hint = raw.len().checked_sub(4).map_or(0, |at| le32(raw, at));
        inflate(flate2::read::MultiGzDecoder::new(raw), hint)?.0
    } else {
        raw.to_vec()
    };
    if !stream.starts_with(b"PK\x03\x04") {
        return Ok(Lines {
            data: stream,
            pos: 0,
            eof: false,
            zip: None,
        });
    }
    // file.c: skip the signature and 22 bytes, read the name's and the
    // extra field's lengths, skip both, then raw DEFLATE. Why not the zip
    // crate: libcaca reads only the first local header, ignoring the
    // method, the sizes and the central directory (toilet spec, Tech
    // Stack), and sb must read the same files the same way.
    let le = |at: usize| {
        usize::from(u16::from_le_bytes([
            byte(&stream, at),
            byte(&stream, at + 1),
        ]))
    };
    let start = 30 + le(26) + le(28);
    let rest = stream.get(start..).unwrap_or(&[]);
    // The local header's uncompressed size, or ZIP64's in the extra field
    // (as toilet's zipped fonts have it), which libcaca doesn't read: a
    // size hint only.
    let mut hint = le32(&stream, 22);
    let extra = 30 + le(26);
    if hint == 0xffff_ffff && le(extra) == 1 {
        hint = le32(&stream, extra + 4);
    }
    let (data, clean_end) = inflate(flate2::read::DeflateDecoder::new(rest), hint)?;
    Ok(Lines {
        data,
        pos: 0,
        eof: false,
        zip: Some(clean_end),
    })
}

/// The little-endian `u32` at `at` (0 past the end), as a size.
fn le32(data: &[u8], at: usize) -> usize {
    let bytes = [0, 1, 2, 3].map(|k| byte(data, at + k));
    usize::try_from(u32::from_le_bytes(bytes)).unwrap_or(0)
}

fn byte(data: &[u8], at: usize) -> u8 {
    data.get(at).copied().unwrap_or(0)
}

/// What a decoder gives up to its error or its end, and whether it
/// reached the end; past the cap, an error. `read_to_end` keeps what was
/// read before an error and retries an interruption. `hint` sizes the
/// buffer, within the cap, and changes nothing else.
fn inflate(reader: impl std::io::Read, hint: usize) -> Result<(Vec<u8>, bool), String> {
    let cap = usize::try_from(MAX_INFLATED_BYTES).unwrap_or(0);
    let mut out = Vec::with_capacity(hint.min(cap));
    let clean_end = reader
        .take(MAX_INFLATED_BYTES + 1)
        .read_to_end(&mut out)
        .is_ok();
    if u64::try_from(out.len()).unwrap_or(u64::MAX) > MAX_INFLATED_BYTES {
        return Err(format!("inflates past {MAX_INFLATED_BYTES} bytes"));
    }
    Ok((out, clean_end))
}

/// A font's bytes, read line by line.
#[derive(Debug)]
pub(crate) struct Lines {
    data: Vec<u8>,
    pos: usize,
    eof: bool,
    /// For a ZIP entry, whether its DEFLATE stream ended cleanly.
    zip: Option<bool>,
}

impl Lines {
    /// `caca_file_gets(f, buf, 2048)`: the next line with its `\n`, at
    /// most 2047 bytes (2048 from a ZIP entry, whose reader leaves no room
    /// for the NUL), cut at a NUL as the parser's `strchr` cuts it; `None`
    /// past the end.
    pub(crate) fn gets(&mut self) -> Option<&[u8]> {
        let limit = if self.zip.is_some() { 2048 } else { 2047 };
        if self.pos >= self.data.len() {
            // gzgets: a read past the end sets gzeof.
            if self.zip.is_none() {
                self.eof = true;
            }
            return None;
        }
        let start = self.pos;
        let rest = &self.data[start..];
        let mut len = rest.len().min(limit);
        if let Some(nl) = rest[..len].iter().position(|&b| b == b'\n') {
            len = nl + 1;
        }
        let line = &rest[..len];
        let ends_line = line.last() == Some(&b'\n');
        let cut = line.iter().position(|&b| b == 0).unwrap_or(len);
        self.pos += len;
        if self.pos >= self.data.len() {
            match self.zip {
                // zipread sets eof with the stream's last byte.
                Some(clean_end) => self.eof = clean_end,
                // gzgets sets it when the line ran into the end.
                None => self.eof = !ends_line && len < limit,
            }
        }
        Some(&self.data[start..start + cut])
    }

    /// `caca_file_eof`.
    pub(crate) fn eof(&self) -> bool {
        self.eof
    }
}

#[cfg(test)]
mod tests {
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
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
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
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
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
}
