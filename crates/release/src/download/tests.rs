use std::os::unix::fs::MetadataExt as _;

use super::*;

/// A download of `bytes` in `dir`.
fn downloaded(dir: &Path, bytes: &[u8]) -> Downloaded {
    let file = tempfile::Builder::new()
        .prefix("sb-")
        .tempfile_in(dir)
        .expect("staged");
    std::fs::write(file.path(), bytes).expect("bytes");
    Downloaded(file.into_temp_path())
}

/// The asset `bytes` would download as.
fn asset(bytes: &[u8]) -> Asset {
    let url = reqwest::Url::parse("https://example.com/sb_linux_amd64").expect("url");
    let size = u64::try_from(bytes.len()).expect("size");
    let digest = crate::sha256_reader(bytes).expect("digest");
    Asset::pinned(url, size, digest).expect("asset")
}

/// The copy is a new file, its own inode, which no handle to the
/// download reaches, with the download's bytes, made while no child
/// starts; each is removed when dropped.
#[test]
fn a_program_is_copied_to_a_new_file_while_no_child_starts() {
    let dir = tempfile::tempdir().expect("dir");
    let download = downloaded(dir.path(), b"program");
    let into = dir.path().to_path_buf();
    let (download, copy) = sb_cli_core::testing::waits_for_a_fork(move || {
        let copy = copy_program(&download, &into, "sb-", &asset(b"program"));
        (download, copy)
    });
    let copy = copy.expect("copied");
    let inode = |path: &Path| std::fs::metadata(path).expect("meta").ino();
    assert_ne!(inode(download.path()), inode(copy.path()));
    assert_eq!(std::fs::read(copy.path()).expect("copy"), b"program");
    assert_eq!(copy.path().parent(), Some(dir.path()));
    let name = copy.path().file_name().expect("name").to_string_lossy();
    assert!(name.starts_with("sb-"), "{name}");
    let paths = [download.path().to_owned(), copy.path().to_owned()];
    drop((download, copy));
    assert!(paths.iter().all(|path| !path.exists()), "{paths:?}");
}

/// A copy whose bytes aren't the asset's (the download changed after
/// it was verified) is refused and removed.
#[test]
fn a_copy_with_other_bytes_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let download = downloaded(dir.path(), b"swapped");
    let err =
        copy_program(&download, dir.path(), "copy-", &asset(b"program")).expect_err("other bytes");
    assert_eq!(
        err.to_string(),
        "release asset \"sb_linux_amd64\" digest mismatch in its copy"
    );
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .filter(|name| name.to_string_lossy().starts_with("copy-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A copy that can't be made (no such directory) names the asset.
#[test]
fn a_copy_that_cant_be_made_names_the_asset() {
    let dir = tempfile::tempdir().expect("dir");
    let download = downloaded(dir.path(), b"program");
    let err = copy_program(
        &download,
        &dir.path().join("gone"),
        "sb-",
        &asset(b"program"),
    )
    .expect_err("no directory");
    assert!(
        err.to_string()
            .starts_with("copy staged release asset \"sb_linux_amd64\" to run it: "),
        "{err}"
    );
}
