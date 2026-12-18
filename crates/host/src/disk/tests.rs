use super::*;

const GIB: u64 = 1024 * 1024 * 1024;

/// A filesystem of `total` bytes with `free` free, in 4 KiB fragments.
fn fs(total: u64, free: u64, fsid: u64) -> Stats {
    Stats {
        blocks: total / 4096,
        bavail: free / 4096,
        frsize: 4096,
        fsid,
    }
}

fn check(statvfs: fn(&Path) -> io::Result<Stats>, paths: &[&str]) -> Result<(), DiskError> {
    Disk::new().with_statvfs(statvfs).check_disk_space(paths)
}

#[test]
fn enough_space_passes() {
    assert!(check(|_| Ok(fs(100 * GIB, 50 * GIB, 1)), &["/"]).is_ok());
    assert!(check(|_| Ok(fs(100 * GIB, 2 * GIB, 1)), &["/"]).is_ok());
    assert!(check(|_| Ok(fs(100 * GIB, 0, 1)), &[]).is_ok());
}

#[test]
fn under_two_gib_fails_with_sb_gos_text() {
    let error = check(|_| Ok(fs(100 * GIB, 2 * GIB - 4096, 1)), &["/"]).expect_err("full");
    assert_eq!(
        error.to_string(),
        "INSUFFICIENT DISK SPACE - Install cancelled: / is 98.0% full (2.0 GiB free). \
         Free up space on / before continuing"
    );
    let error = check(|_| Ok(fs(10 * GIB, GIB, 1)), &["/"]).expect_err("full");
    assert_eq!(
        error.to_string(),
        "INSUFFICIENT DISK SPACE - Install cancelled: / is 90.0% full (1.0 GiB free). \
         Free up space on / before continuing"
    );
}

#[test]
fn free_space_is_bavail_times_frsize_not_bsize() {
    // 1 KiB fragments: 3 Mi of them is 3 GiB.
    let stats = |_: &Path| {
        Ok(Stats {
            blocks: 10 * 1024 * 1024,
            bavail: 3 * 1024 * 1024,
            frsize: 1024,
            fsid: 1,
        })
    };
    let disk = Disk::new().with_statvfs(stats);
    assert_eq!(disk.free_space(Path::new("/")).expect("free"), 3 * GIB);
    assert!(disk.check_disk_space(&["/"]).is_ok());
}

#[test]
fn the_used_percent_is_sb_gos_formula() {
    let usage = Disk::new()
        .with_statvfs(|_| {
            Ok(Stats {
                blocks: 3,
                bavail: 2,
                frsize: 1,
                fsid: 1,
            })
        })
        .usage(Path::new("/"))
        .expect("usage");
    assert_eq!(format!("{:.1}", usage.used_percent), "33.3");
    assert_eq!(usage.total, 3);
    assert_eq!(usage.free, 2);
}

// The fsid, read-once and walk-up tests resolve real paths: `/` and
// `/proc`, which every Linux host has, and names under them no host
// has; they read no figure of the host's (statvfs is the test's).
#[test]
fn each_filesystem_is_checked_once_by_fsid() {
    // `/proc` shares `/`'s fsid here, so only `/` is checked: a full
    // `/proc` would otherwise fail.
    let stats = |path: &Path| {
        if path == Path::new("/") {
            Ok(fs(100 * GIB, 50 * GIB, 7))
        } else {
            Ok(fs(100 * GIB, 0, 7))
        }
    };
    assert!(check(stats, &["/", "/proc"]).is_ok());
    // Another fsid is checked.
    let stats = |path: &Path| {
        if path == Path::new("/") {
            Ok(fs(100 * GIB, 50 * GIB, 7))
        } else {
            Ok(fs(100 * GIB, 0, 8))
        }
    };
    let error = check(stats, &["/", "/proc"]).expect_err("full");
    assert!(
        error
            .to_string()
            .contains(": /proc is 100.0% full (0 B free)"),
        "{error}"
    );
}

#[test]
fn a_missing_path_is_checked_at_its_nearest_existing_ancestor() {
    let stats = |path: &Path| {
        assert_eq!(path, Path::new("/proc"));
        Ok(fs(100 * GIB, 0, 1))
    };
    let error = check(stats, &["/proc/sb-rust-missing-7fcd24d1/deeper"]).expect_err("full");
    assert!(error.to_string().contains(": /proc is "), "{error}");
}

/// A path whose lookup fails with anything but "not found" is that
/// failure, naming the path: a loop isn't a missing directory to
/// walk up from, and the parent's ample space isn't read.
#[test]
fn a_symlink_loop_is_unreadable_not_absent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mount");
    std::os::unix::fs::symlink("mount", &path).expect("a loop");
    let disk = Disk::new().with_statvfs(|_| Ok(fs(100 * GIB, 50 * GIB, 1)));
    for checked in [path.clone(), path.join("deeper")] {
        let error = disk.check_disk_space(&[&checked]).expect_err("a loop");
        let DiskError::Unreadable { path: named, cause } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(*named, checked, "{error}");
        assert_eq!(cause.raw_os_error(), Some(40), "ELOOP: {error}");
        assert!(
            error.to_string().starts_with(&format!(
                "unable to check disk usage for {}: ",
                checked.display()
            )),
            "{error}"
        );
        let free = disk.free_space(&checked).expect_err("a loop");
        assert!(matches!(free, DiskError::Unreadable { .. }), "{free:?}");
    }
}

/// A permission error on the lookup (root can meet one on a FUSE
/// mount without `allow_root`) is the same failure.
#[test]
fn a_lookup_permission_error_is_unreadable_not_absent() {
    let disk = Disk::new()
        .with_statvfs(|_| Ok(fs(100 * GIB, 50 * GIB, 1)))
        .with_lookup(|path| {
            if path == Path::new("/srv/denied") {
                Err(io::Error::from_raw_os_error(13))
            } else {
                Ok(!path.starts_with("/srv/denied"))
            }
        });
    let error = disk
        .check_disk_space(&["/srv/denied/git"])
        .expect_err("denied");
    assert_eq!(
        error.to_string(),
        "unable to check disk usage for /srv/denied: Permission denied (os error 13)"
    );
}

/// A regular file where a folder on the path belongs (ENOTDIR) is
/// unreadable, not absent: the check doesn't walk up past it.
#[test]
fn a_file_as_a_parent_is_unreadable_not_absent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("opt");
    std::fs::write(&file, "a file").expect("file");
    let checked = file.join("saltbox");
    let error = Disk::new()
        .with_statvfs(|_| Ok(fs(100 * GIB, 50 * GIB, 1)))
        .check_disk_space(&[&checked])
        .expect_err("not a folder");
    let DiskError::Unreadable { path, cause } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*path, checked, "{error}");
    assert_eq!(cause.raw_os_error(), Some(20), "ENOTDIR: {error}");
}

/// A dangling link is a missing path, as its target is: the check
/// walks up from it.
#[test]
fn a_missing_leaf_still_walks_up() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dangling = dir.path().join("dangling");
    std::os::unix::fs::symlink("sb-rust-missing-7fcd24d1", &dangling).expect("link");
    assert_eq!(
        nearest_existing(&dangling.join("x"), Path::try_exists).expect("walked"),
        dir.path()
    );
    assert_eq!(
        nearest_existing(&dir.path().join("missing/deeper"), Path::try_exists).expect("walked"),
        dir.path()
    );
}

#[test]
fn the_same_resolved_path_is_read_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let stats = |_: &Path| {
        READS.fetch_add(1, Ordering::SeqCst);
        Ok(fs(100 * GIB, 50 * GIB, 1))
    };
    check(stats, &["/", "/sb-rust-missing-7fcd24d1", "//"]).expect("ok");
    assert_eq!(READS.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_read_nests_sb_gos_text() {
    let error = check(|_| Err(io::Error::from_raw_os_error(13)), &["/"]).expect_err("failed");
    assert_eq!(
        error.to_string(),
        "unable to check disk usage for /: Permission denied (os error 13)"
    );
}

#[test]
fn zero_blocks_is_sb_gos_error() {
    let error = check(|_| Ok(fs(0, 0, 1)), &["/"]).expect_err("failed");
    assert_eq!(
        error.to_string(),
        "unable to check disk usage for /: filesystem stats for / reported zero blocks"
    );
    let free = Disk::new()
        .with_statvfs(|_| Ok(fs(0, 0, 1)))
        .free_space(Path::new("/"));
    assert!(matches!(free, Err(DiskError::Unreadable { .. })));
}

#[test]
fn the_forced_error_is_full_with_nothing_free() {
    assert_eq!(
        disk_space_error(Path::new("/opt")).to_string(),
        "INSUFFICIENT DISK SPACE - Install cancelled: /opt is 100.0% full (0 B free). \
         Free up space on /opt before continuing"
    );
}

/// The real call's smoke test, on the host's `/` on purpose: any
/// host's has blocks and a fragment size; the figures' handling has
/// the invented cases above.
#[test]
fn the_system_statvfs_reads_the_root() {
    let stats = statvfs(Path::new("/")).expect("statvfs");
    assert!(stats.blocks > 0 && stats.frsize > 0, "{stats:?}");
    let free = free_space(Path::new("/sb-rust-missing-7fcd24d1")).expect("free");
    assert!(free <= stats.blocks * stats.frsize);
    let error = Disk::new()
        .usage(Path::new("/sb-rust-missing-7fcd24d1"))
        .expect_err("missing");
    assert!(error.to_string().contains("No such file"), "{error}");
}

#[test]
fn the_public_check_reads_the_system() {
    // Whatever the host's space, a check that passes or fails names `/`.
    match check_disk_space(&["/"]) {
        Ok(()) => assert!(free_space(Path::new("/")).expect("free") >= MIN_FREE),
        Err(error) => assert!(error.to_string().contains(" / is "), "{error}"),
    }
}

#[test]
fn nearest_existing_walks_up_and_cleans() {
    let nearest_existing =
        |path: &Path| super::nearest_existing(path, Path::try_exists).expect("walked");
    assert_eq!(nearest_existing(Path::new("/")), Path::new("/"));
    assert_eq!(
        nearest_existing(Path::new("/proc/./sb-rust-missing-7fcd24d1/x")),
        Path::new("/proc")
    );
    assert_eq!(nearest_existing(Path::new("//proc//")), Path::new("/proc"));
    assert_eq!(
        nearest_existing(Path::new("sb-rust-missing-7fcd24d1/x")),
        Path::new(".")
    );
}

#[test]
fn bytes_read_as_sb_gos() {
    let cases = [
        (0, "0 B"),
        (1023, "1023 B"),
        (1024, "1.0 KiB"),
        (1536, "1.5 KiB"),
        (1024 * 1024 - 1, "1024.0 KiB"),
        (1024 * 1024, "1.0 MiB"),
        (2 * GIB - 4096, "2.0 GiB"),
        (5 * GIB / 2, "2.5 GiB"),
        (1024 * GIB, "1.0 TiB"),
        (u64::MAX, "16.0 EiB"),
    ];
    for (bytes, text) in cases {
        assert_eq!(format_bytes(bytes), text, "{bytes}");
    }
}

#[test]
fn to_f64_rounds_to_nearest() {
    for value in [
        0,
        1,
        u64::from(u32::MAX),
        1 << 32,
        (1 << 53) + 1,
        u64::MAX,
        12_345_678_901_234_567,
    ] {
        // std's parse rounds to nearest, ties to even, as a cast does.
        let cast: f64 = value.to_string().parse().expect("parse");
        assert_eq!(to_f64(value).to_bits(), cast.to_bits(), "{value}");
    }
}
