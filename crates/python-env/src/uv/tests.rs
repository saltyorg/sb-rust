use super::*;

#[test]
fn the_version_is_the_second_field() {
    let got = parse_version("uv", "uv 0.13.4 (0cf2d7a 2026-11-01)\n").expect("parsed");
    assert_eq!(got, "0.13.4");
    let got = parse_version("uvx", "  uvx 0.13.4\n").expect("parsed");
    assert_eq!(got, "0.13.4");
}

/// sb-go's text, the output trimmed and quoted.
#[test]
fn other_output_is_refused() {
    for bad in ["", "uv", "uvx 0.13.4", "error: no\n"] {
        let err = parse_version("uv", bad).expect_err(bad);
        assert_eq!(
            err.to_string(),
            format!("unexpected uv version output {:?}", bad.trim())
        );
    }
}

#[test]
fn the_asset_is_the_builds_architecture() {
    assert_eq!(
        asset_name(Arch::Amd64),
        "uv-x86_64-unknown-linux-gnu.tar.gz"
    );
    assert_eq!(
        asset_name(Arch::Arm64),
        "uv-aarch64-unknown-linux-gnu.tar.gz"
    );
}

/// One entry of a test archive.
enum Entry<'a> {
    File(&'a str, &'a [u8]),
    Symlink(&'a str),
    Dir(&'a str),
}

/// A tar.gz of `entries`, built with tar's `Builder`
/// (<https://docs.rs/tar/0.4.46/tar/struct.Builder.html>).
fn archive(entries: &[Entry<'_>]) -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gzip);
    for entry in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        match entry {
            Entry::File(path, body) => {
                header.set_size(body.len() as u64);
                tar.append_data(&mut header, path, *body).expect("file");
            }
            Entry::Symlink(path) => {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                tar.append_link(&mut header, path, "/bin/sh").expect("link");
            }
            Entry::Dir(path) => {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                tar.append_data(&mut header, path, io::empty())
                    .expect("dir");
            }
        }
    }
    tar.into_inner().expect("tar").finish().expect("gzip")
}

/// The extraction's cause, for `name` only: the binary it names is
/// checked by the caller.
fn cause(result: Result<(), UvError>, name: &str) -> Result<(), ExtractError> {
    match result {
        Ok(()) => Ok(()),
        Err(UvError::Extract { name: named, cause }) if named == name => Err(cause),
        Err(other) => panic!("not an extraction of {name}: {other}"),
    }
}

/// `bytes` as an archive in a temporary directory, and `name`
/// extracted from it to `staged` there (cap 16 bytes): the result and
/// what was written.
fn extracted(bytes: &[u8], name: &'static str) -> (Result<(), ExtractError>, Option<Vec<u8>>) {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, bytes).expect("archive");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    let result = cause(extract(&path, &[name], &staging, 16), name);
    let written = std::fs::read(staging.join(name)).ok();
    (result, written)
}

#[test]
fn nested_and_top_level_names_are_extracted() {
    let bytes = archive(&[
        Entry::Dir("uv-x86_64-unknown-linux-gnu/"),
        Entry::File("uv-x86_64-unknown-linux-gnu/uvx", b"the uvx"),
        Entry::File("uv-x86_64-unknown-linux-gnu/uv", b"the uv"),
    ]);
    let (result, written) = extracted(&bytes, "uv");
    result.expect("uv");
    assert_eq!(written.as_deref(), Some(b"the uv".as_slice()));
    let (result, written) = extracted(&bytes, "uvx");
    result.expect("uvx");
    assert_eq!(written.as_deref(), Some(b"the uvx".as_slice()));
    let top = archive(&[Entry::File("uv", b"top uv")]);
    let (result, written) = extracted(&top, "uv");
    result.expect("top-level uv");
    assert_eq!(written.as_deref(), Some(b"top uv".as_slice()));
}

/// Only the name or a `/<name>` suffix counts: `uvx` isn't `uv`, nor
/// is `not-uv`; the first match is the one taken.
#[test]
fn only_the_exact_name_matches_and_the_first_wins() {
    let bytes = archive(&[
        Entry::File("dir/uvx", b"uvx"),
        Entry::File("dir/not-uv", b"not"),
        Entry::File("a/uv", b"first"),
        Entry::File("b/uv", b"second"),
    ]);
    let (result, written) = extracted(&bytes, "uv");
    result.expect("uv");
    assert_eq!(written.as_deref(), Some(b"first".as_slice()));
}

/// A `../uv` entry is written to the staged name, nowhere else.
#[test]
fn an_entry_outside_the_archive_is_written_to_the_staged_name() {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gzip);
    // tar's `set_path` refuses `..`; the name field is written raw, as
    // a hostile archive would hold it.
    let mut header = tar::Header::new_gnu();
    header.as_old_mut().name[..5].copy_from_slice(b"../uv");
    header.set_size(4);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append(&header, b"evil".as_slice()).expect("entry");
    let bytes = tar.into_inner().expect("tar").finish().expect("gzip");
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, bytes).expect("archive");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    extract(&path, &["uv"], &staging, 16).expect("extracted");
    assert_eq!(std::fs::read(staging.join("uv")).expect("staged"), b"evil");
    assert!(!dir.path().join("uv").exists());
}

#[test]
fn a_link_or_directory_named_uv_is_refused() {
    for entries in [
        [Entry::Symlink("dir/uv")],
        [Entry::Dir("dir/uv")],
        [Entry::Symlink("uv")],
    ] {
        let (result, written) = extracted(&archive(&entries), "uv");
        assert_eq!(
            result.expect_err("not regular").to_string(),
            "uv archive entry is not a regular file"
        );
        assert_eq!(written, None);
    }
    // A directory spelt `uv/` is not `uv`: the binary is missing.
    let (result, _) = extracted(&archive(&[Entry::Dir("uv/")]), "uv");
    assert_eq!(
        result.expect_err("missing").to_string(),
        "uv binary not found in tarball"
    );
}

#[test]
fn an_empty_or_oversized_entry_is_refused() {
    let (result, written) = extracted(&archive(&[Entry::File("d/uv", b"")]), "uv");
    assert_eq!(
        result.expect_err("empty").to_string(),
        "uv archive entry has invalid size 0"
    );
    assert_eq!(written, None);
    let at_cap = [7u8; 16];
    let (result, _) = extracted(&archive(&[Entry::File("d/uv", &at_cap)]), "uv");
    result.expect("at the cap");
    let over = [7u8; 17];
    let (result, written) = extracted(&archive(&[Entry::File("d/uv", &over)]), "uv");
    assert_eq!(
        result.expect_err("oversized").to_string(),
        "uv archive entry has invalid size 17"
    );
    assert_eq!(written, None);
}

#[test]
fn a_missing_uvx_is_named() {
    let (result, _) = extracted(&archive(&[Entry::File("d/uv", b"uv")]), "uvx");
    assert_eq!(
        result.expect_err("missing").to_string(),
        "uvx binary not found in tarball"
    );
}

/// A tar cut inside the binary's data, in a whole gzip stream: the
/// entry reads short, and sb-go's text names both sizes.
#[test]
fn a_short_entry_is_a_size_mismatch() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(16);
    header.set_mode(0o755);
    tar.append_data(&mut header, "d/uv", [b'x'; 16].as_slice())
        .expect("entry");
    let whole = tar.into_inner().expect("tar");
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    io::Write::write_all(&mut gzip, &whole[..512 + 8]).expect("gzip");
    let (result, _) = extracted(&gzip.finish().expect("gzip"), "uv");
    assert_eq!(
        result.expect_err("short").to_string(),
        "uv archive entry size mismatch: expected 16 bytes, got 8"
    );
}

/// A gzip stream cut inside the binary's data fails as the copy's
/// read error: deflate's stored blocks keep the tar's bytes in place,
/// so the cut lands 8 bytes into the entry's 16 (gzip's 10-byte header,
/// the block's 5, tar's 512).
#[test]
fn a_truncated_gzip_stream_fails() {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    let mut tar = tar::Builder::new(gzip);
    let mut header = tar::Header::new_gnu();
    header.set_size(16);
    header.set_mode(0o755);
    tar.append_data(&mut header, "d/uv", [b'x'; 16].as_slice())
        .expect("entry");
    let whole = tar.into_inner().expect("tar").finish().expect("gzip");
    let (result, _) = extracted(&whole[..10 + 5 + 512 + 8], "uv");
    let err = result.expect_err("truncated").to_string();
    assert!(err.starts_with("error writing uv binary: "), "{err}");
}

#[test]
fn a_file_that_isnt_gzip_or_is_missing_is_named() {
    let (result, _) = extracted(b"not a gzip archive", "uv");
    let err = result.expect_err("not gzip").to_string();
    assert!(err.starts_with("error creating gzip reader: "), "{err}");
    let dir = tempfile::tempdir().expect("dir");
    let err = cause(
        extract(&dir.path().join("gone"), &["uv"], dir.path(), 16),
        "uv",
    )
    .expect_err("missing");
    assert!(
        err.to_string().starts_with("error opening tarball: "),
        "{err}"
    );
}

/// The staged name is made new: an existing file there is an error,
/// never written through.
#[test]
fn the_staged_file_is_made_new() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, archive(&[Entry::File("d/uv", b"uv")])).expect("archive");
    let staged = dir.path().join("uv");
    std::fs::write(&staged, "already").expect("existing");
    let err = cause(extract(&path, &["uv"], dir.path(), 16), "uv").expect_err("exists");
    assert!(
        err.to_string()
            .starts_with("error opening staged uv binary: "),
        "{err}"
    );
    assert_eq!(std::fs::read(&staged).expect("kept"), b"already");
}

/// The binary is written under cli-core's fork lock: never while a
/// child starts, which would inherit its write handle (ETXTBSY when
/// the probe runs it).
#[test]
fn the_binary_is_not_written_while_a_child_starts() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, archive(&[Entry::File("d/uv", b"uv")])).expect("archive");
    let staged = dir.path().join("uv");
    let (from, into) = (path, dir.path().to_path_buf());
    sb_cli_core::testing::waits_for_a_fork(move || extract(&from, &["uv"], &into, 16))
        .expect("extract");
    assert_eq!(std::fs::read(&staged).expect("staged"), b"uv");
}

/// The entry is decompressed before the fork lock is taken: while a
/// child start is held, its bytes are already in a scratch file
/// beside the staged name, which isn't made until the lock is had.
#[test]
fn the_binary_is_decompressed_outside_the_fork_lock() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, archive(&[Entry::File("d/uv", b"the uv binary")])).expect("archive");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    let held = sb_cli_core::testing::fork_held();
    let (from, into) = (path, staging.clone());
    let work = std::thread::spawn(move || extract(&from, &["uv"], &into, 64));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let unpacked = loop {
        let found = std::fs::read_dir(&staging)
            .expect("list")
            .filter_map(Result::ok)
            .any(|entry| std::fs::read(entry.path()).is_ok_and(|bytes| bytes == b"the uv binary"));
        if found || std::time::Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        unpacked,
        "nothing decompressed while a child start was held"
    );
    assert!(
        !staging.join("uv").exists(),
        "the staged name made under a child start"
    );
    assert!(!work.is_finished(), "finished while a child was starting");
    drop(held);
    work.join().expect("work").expect("extract");
    assert_eq!(
        std::fs::read(staging.join("uv")).expect("uv"),
        b"the uv binary"
    );
    let left: Vec<_> = std::fs::read_dir(&staging)
        .expect("list")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(left, ["uv"], "the scratch file is removed");
}

/// uv and uvx come from one pass over the archive: it is opened once
/// (inotify's `IN_OPEN` on it,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/inotify/index.html>), and
/// both are written, whichever comes first in it.
#[test]
fn both_binaries_come_from_one_pass() {
    use rustix::fs::inotify;
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    let bytes = archive(&[
        Entry::Dir("uv-x86_64-unknown-linux-gnu/"),
        Entry::File("uv-x86_64-unknown-linux-gnu/uvx", b"the uvx"),
        Entry::File("uv-x86_64-unknown-linux-gnu/uv", b"the uv"),
    ]);
    std::fs::write(&path, bytes).expect("archive");
    let watcher = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
        .expect("inotify");
    // Closes too: inotify merges an event identical to the last one
    // unread, so two opens in a row would read as one.
    inotify::add_watch(
        &watcher,
        &path,
        inotify::WatchFlags::OPEN | inotify::WatchFlags::CLOSE_NOWRITE,
    )
    .expect("watch");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    extract(&path, &NAMES, &staging, 16).expect("extracted");
    assert_eq!(std::fs::read(staging.join("uv")).expect("uv"), b"the uv");
    assert_eq!(std::fs::read(staging.join("uvx")).expect("uvx"), b"the uvx");
    let mut buf = [std::mem::MaybeUninit::uninit(); 1024];
    let mut events = inotify::Reader::new(&watcher, &mut buf);
    let mut opens = 0;
    loop {
        match events.next() {
            Ok(event) if event.events().contains(inotify::ReadFlags::OPEN) => opens += 1,
            Ok(_) => {}
            Err(rustix::io::Errno::AGAIN) => break,
            Err(err) => panic!("inotify read: {err}"),
        }
    }
    assert_eq!(opens, 1, "the archive is read once");
}

/// An archive with uv and no uvx: uv is written, and the error names
/// uvx.
#[test]
fn a_missing_uvx_beside_uv_is_named() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, archive(&[Entry::File("d/uv", b"uv")])).expect("archive");
    let err = extract(&path, &NAMES, dir.path(), 16).expect_err("no uvx");
    assert_eq!(
        err.to_string(),
        "error extracting uvx binary: uvx binary not found in tarball"
    );
    assert_eq!(std::fs::read(dir.path().join("uv")).expect("uv"), b"uv");
    // Neither: the first missing one, uv, is named.
    let empty = dir.path().join("empty.tar.gz");
    std::fs::write(&empty, archive(&[Entry::File("d/other", b"x")])).expect("archive");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    let err = extract(&empty, &NAMES, &staging, 16).expect_err("neither");
    assert_eq!(
        err.to_string(),
        "error extracting uv binary: uv binary not found in tarball"
    );
}

/// Each binary's own checks name it in a pass over both: an oversized
/// uvx after a good uv, and a stream cut inside uvx's data.
/// A scratch file that can't be made is its own error, not the staged
/// binary's open.
#[test]
fn a_scratch_file_that_cant_be_made_is_named() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    std::fs::write(&path, archive(&[Entry::File("d/uv", b"uv")])).expect("archive");
    let staging = dir.path().join("missing");
    let err = extract(&path, &["uv"], &staging, 16).expect_err("no staging");
    let text = err.to_string();
    assert!(
        text.starts_with(&format!(
            "error extracting uv binary: error creating a scratch file for the uv binary in {}: ",
            staging.display()
        )),
        "{text}"
    );
}

#[test]
fn each_binarys_failure_names_it() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("uv.tar.gz");
    let over = [7u8; 17];
    std::fs::write(
        &path,
        archive(&[Entry::File("d/uv", b"uv"), Entry::File("d/uvx", &over)]),
    )
    .expect("archive");
    let err = extract(&path, &NAMES, dir.path(), 16).expect_err("oversized");
    assert_eq!(
        err.to_string(),
        "error extracting uvx binary: uvx archive entry has invalid size 17"
    );
    assert!(!dir.path().join("uvx").exists());
    // Stored deflate blocks keep the tar's bytes in place: gzip's
    // 10-byte header, the block's 5, uv's header and padded data
    // (1024), uvx's header (512), then 8 of uvx's 16 bytes.
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    let mut tar = tar::Builder::new(gzip);
    for name in ["d/uv", "d/uvx"] {
        let mut header = tar::Header::new_gnu();
        header.set_size(16);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, [b'x'; 16].as_slice())
            .expect("entry");
    }
    let whole = tar.into_inner().expect("tar").finish().expect("gzip");
    let cut = dir.path().join("cut.tar.gz");
    std::fs::write(&cut, &whole[..10 + 5 + 1024 + 512 + 8]).expect("archive");
    let staging = dir.path().join("staging");
    std::fs::create_dir(&staging).expect("staging");
    let err = extract(&cut, &NAMES, &staging, 16)
        .expect_err("cut")
        .to_string();
    assert!(
        err.starts_with("error extracting uvx binary: error writing uv binary: "),
        "{err}"
    );
}
