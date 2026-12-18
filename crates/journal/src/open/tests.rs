use super::*;
use std::os::unix::fs::symlink;

fn kind(r: Result<Handle, ReadErrorKind>) -> ReadErrorKind {
    r.expect_err("refused")
}

/// A FIFO where a journal file was: the open doesn't wait for a writer
/// (the test would hang), and the FIFO is refused as not a regular
/// file.
#[test]
fn a_fifo_does_not_block_and_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let fifo = dir.path().join("system.journal");
    rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::RUSR).expect("mkfifo");
    let opener = Opener::default();
    assert!(matches!(
        kind(opener.open(&fifo)),
        ReadErrorKind::NotRegular
    ));
    // Refused before it became a journal file's handle: not counted.
    assert_eq!((opener.counts().opens, opener.counts().closes), (0, 0));
    let err: io::Error = open_regular(&fifo, OFlags::empty())
        .expect_err("refused")
        .into();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(err.to_string(), "not a regular file");
}

/// A symlinked journal file isn't followed: its own error (Difference
/// 4), while the file it names opens.
#[test]
fn a_symlinked_file_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let target = dir.path().join("real.journal");
    std::fs::write(&target, b"x").expect("write");
    let link = dir.path().join("link.journal");
    symlink(&target, &link).expect("link");
    let opener = Opener::default();
    assert!(matches!(kind(opener.open(&link)), ReadErrorKind::Symlink));
    assert!(opener.open(&target).is_ok());
    // A dangling one is refused the same way.
    let dangling = dir.path().join("dangling.journal");
    symlink(dir.path().join("gone"), &dangling).expect("link");
    assert!(matches!(
        kind(opener.open(&dangling)),
        ReadErrorKind::Symlink
    ));
}

/// A symlinked directory is followed: a file under it opens.
#[test]
fn a_symlinked_directory_is_followed() {
    let dir = tempfile::tempdir().expect("dir");
    let real = dir.path().join("real");
    std::fs::create_dir(&real).expect("dir");
    std::fs::write(real.join("system.journal"), b"x").expect("write");
    symlink(&real, dir.path().join("linked")).expect("link");
    let opener = Opener::default();
    assert!(
        opener
            .open(&dir.path().join("linked/system.journal"))
            .is_ok()
    );
}

/// ELOOP from a loop of directory symlinks in the path isn't taken for
/// a symlinked file: it is the system's error.
#[test]
fn a_loop_in_the_directories_is_the_systems_error() {
    let dir = tempfile::tempdir().expect("dir");
    symlink(dir.path().join("b"), dir.path().join("a")).expect("link");
    symlink(dir.path().join("a"), dir.path().join("b")).expect("link");
    let err = kind(Opener::default().open(&dir.path().join("a/system.journal")));
    let ReadErrorKind::Io { context, source } = err else {
        panic!("{err:?}");
    };
    assert_eq!(context, "open");
    assert_eq!(
        source.raw_os_error(),
        Some(rustix::io::Errno::LOOP.raw_os_error())
    );
}

/// A missing file and a directory: the system's errors, named by what
/// failed.
#[test]
fn other_failures_are_the_systems_errors() {
    let dir = tempfile::tempdir().expect("dir");
    let err = kind(Opener::default().open(&dir.path().join("gone.journal")));
    assert!(
        matches!(&err, ReadErrorKind::Io { context, source } if context == "open" && source.kind() == io::ErrorKind::NotFound),
        "{err:?}"
    );
    // A directory opens read-only, and fstat refuses it.
    assert!(matches!(
        kind(Opener::default().open(dir.path())),
        ReadErrorKind::NotRegular
    ));
    for refused in [
        Refused::Open(io::Error::other("x")),
        Refused::Fstat(io::Error::other("x")),
    ] {
        assert_eq!(io::Error::from(refused).to_string(), "x");
    }
}

/// Every pread is counted, and a file is counted closed when its
/// handle is dropped; each opener counts only its own files.
#[test]
fn the_opener_counts_opens_closes_and_preads() {
    let file = tempfile::NamedTempFile::new().expect("temp");
    std::fs::write(file.path(), b"0123456789").expect("write");
    let opener = Opener::default();
    let other = Opener::default();
    let h = opener.open(file.path()).expect("opens");
    let mut buf = [0u8; 4];
    assert_eq!(h.read_at(&mut buf, 2).expect("read"), 4);
    assert_eq!(&buf, b"2345");
    h.read_exact_at(&mut buf, 6).expect("read");
    assert_eq!(&buf, b"6789");
    assert!(h.read_exact_at(&mut buf, 8).is_err());
    let meta = h.metadata().expect("fstat");
    assert_eq!(meta.len(), 10);
    assert_eq!(h.inode(), (meta.dev(), meta.ino()));
    let shared = opener.clone();
    assert_eq!(
        shared.counts(),
        Counts {
            opens: 1,
            closes: 0,
            preads: 3
        }
    );
    drop(h);
    assert_eq!(opener.counts().closes, 1);
    assert_eq!(other.counts(), Counts::default());
}

/// A file of `len` bytes, each its offset modulo 251, opened through
/// `opener`.
fn patterned(len: usize) -> (tempfile::NamedTempFile, Opener, Handle) {
    let file = tempfile::NamedTempFile::new().expect("temp");
    let bytes: Vec<u8> = (0..len)
        .map(|i| u8::try_from(i % 251).expect("small"))
        .collect();
    std::fs::write(file.path(), bytes).expect("write");
    let opener = Opener::default();
    let h = opener.open(file.path()).expect("opens");
    (file, opener, h)
}

fn expected(offset: usize, len: usize) -> Vec<u8> {
    (offset..offset + len)
        .map(|i| u8::try_from(i % 251).expect("small"))
        .collect()
}

/// Reads within a kept block cost no pread; one across two blocks
/// reads both; the bytes are the file's wherever they lie.
#[test]
fn blocks_serve_reads_from_one_pread_a_block() {
    let (_file, opener, h) = patterned(3 * BLOCK);
    let mut blocks = Blocks::default();
    let mut buf = vec![0u8; 100];
    blocks.read_exact_at(&h, 0, &mut buf, 300).expect("reads");
    assert_eq!(buf, expected(300, 100));
    blocks.read_exact_at(&h, 0, &mut buf, 5_000).expect("reads");
    assert_eq!(buf, expected(5_000, 100));
    assert_eq!(opener.counts().preads, 1);
    let across = BLOCK - 40;
    blocks
        .read_exact_at(&h, 0, &mut buf, across as u64)
        .expect("reads");
    assert_eq!(buf, expected(across, 100));
    assert_eq!(opener.counts().preads, 2);
    // A whole block from its start, from what is kept.
    let mut whole = vec![0u8; BLOCK];
    blocks
        .read_exact_at(&h, 0, &mut whole, BLOCK as u64)
        .expect("reads");
    assert_eq!(whole, expected(BLOCK, BLOCK));
    assert_eq!(opener.counts().preads, 2);
}

/// A read larger than a block is one pread of its own, and keeps
/// nothing.
#[test]
fn a_read_larger_than_a_block_goes_straight_to_the_file() {
    let (_file, opener, h) = patterned(3 * BLOCK);
    let mut blocks = Blocks::default();
    let mut buf = vec![0u8; BLOCK + 1];
    blocks.read_exact_at(&h, 0, &mut buf, 7).expect("reads");
    assert_eq!(buf, expected(7, BLOCK + 1));
    assert_eq!(opener.counts().preads, 1);
    assert_eq!(blocks.kept.len(), 0);
}

/// At the file's end the block is short: what it holds is served, a
/// read past it fails as a direct read does, and an offset past the
/// end fails the same.
#[test]
fn a_read_past_the_end_fails_as_a_direct_read_does() {
    let (_file, opener, h) = patterned(BLOCK + 10);
    let mut blocks = Blocks::default();
    let mut buf = vec![0u8; 8];
    blocks
        .read_exact_at(&h, 0, &mut buf, BLOCK as u64 + 2)
        .expect("reads");
    assert_eq!(buf, expected(BLOCK + 2, 8));
    let err = blocks
        .read_exact_at(&h, 0, &mut buf, BLOCK as u64 + 5)
        .expect_err("past the end");
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    let err = blocks
        .read_exact_at(&h, 0, &mut buf, 3 * BLOCK as u64)
        .expect_err("past the end");
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    // The short block, the direct read after it, the empty block and
    // the direct read after that.
    assert_eq!(opener.counts().preads, 4);
}

/// `KEPT` blocks are kept, for every file of the scan together, the one
/// read longest ago going first; a read of a kept block keeps it.
#[test]
fn kept_blocks_are_evicted_least_recently_used_first() {
    let (_file, opener, h) = patterned((KEPT + 2) * BLOCK);
    let (_other_file, other_opener, other) = patterned(BLOCK);
    let mut blocks = Blocks::default();
    let mut buf = [0u8; 4];
    let mut read = |blocks: &mut Blocks, file: &Handle, id: usize, block: usize| {
        blocks
            .read_exact_at(file, id, &mut buf, (block * BLOCK + 1) as u64)
            .expect("reads");
        assert_eq!(buf.to_vec(), expected(block * BLOCK + 1, 4));
    };
    for block in 0..KEPT {
        read(&mut blocks, &h, 0, block);
    }
    assert_eq!(opener.counts().preads, KEPT as u64);
    // Block 0 used again, then another file's block 0: block 1 goes.
    read(&mut blocks, &h, 0, 0);
    read(&mut blocks, &other, 1, 0);
    assert_eq!(
        (opener.counts().preads, other_opener.counts().preads),
        (KEPT as u64, 1)
    );
    for block in std::iter::once(0).chain(2..KEPT) {
        read(&mut blocks, &h, 0, block);
    }
    assert_eq!(opener.counts().preads, KEPT as u64);
    read(&mut blocks, &h, 0, 1);
    assert_eq!(opener.counts().preads, KEPT as u64 + 1);
    assert_eq!(blocks.kept.len(), KEPT);
    assert!(blocks.kept.iter().all(|(_, bytes)| bytes.len() == BLOCK));
}

/// The machine-id file: read through a symlink, at most 64 bytes, and
/// refused when it isn't a regular file.
#[test]
fn the_machine_id_file_is_read_bounded() {
    let dir = tempfile::tempdir().expect("dir");
    let id = dir.path().join("machine-id");
    std::fs::write(&id, "a".repeat(100)).expect("write");
    assert_eq!(read_machine_id(&id).expect("reads").len(), 64);
    let link = dir.path().join("link");
    symlink(&id, &link).expect("link");
    assert_eq!(read_machine_id(&link).expect("reads").len(), 64);
    let err = read_machine_id(dir.path()).expect_err("a directory");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        read_machine_id(&dir.path().join("gone"))
            .expect_err("missing")
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn the_default_host_is_the_systems() {
    let host = Host::default();
    assert_eq!(host.machine_id, Path::new("/etc/machine-id"));
    assert_eq!(
        host.roots,
        [
            PathBuf::from("/run/log/journal"),
            PathBuf::from("/var/log/journal")
        ]
    );
}
