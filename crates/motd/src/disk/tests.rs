use super::*;
use anstyle::RgbColor;

fn fixture() -> Vec<Mount> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mountinfo");
    mounts(&std::fs::read(path).unwrap())
}

fn mount(source: &str, point: &str, root: &str, fs_type: &str, dev: u64) -> Mount {
    Mount {
        source: source.to_string(),
        point: PathBuf::from(point),
        root: root.to_string(),
        fs_type: fs_type.to_string(),
        dev,
    }
}

fn points(list: &[&Mount]) -> Vec<String> {
    list.iter().map(|m| m.point.display().to_string()).collect()
}

/// The fixture's `stat(2)` devices: each mount's own, but the bind
/// mount shares /mnt/local's.
fn device(point: &Path) -> Option<u64> {
    let dev = match point.to_str()? {
        "/dev" => rustix::fs::makedev(0, 5),
        "/" => rustix::fs::makedev(8, 2),
        "/sys/fs/cgroup" => rustix::fs::makedev(0, 28),
        "/snap/core20/2318" => rustix::fs::makedev(7, 0),
        "/boot/efi" => rustix::fs::makedev(8, 1),
        "/mnt/local" | "/mnt/media library" => rustix::fs::makedev(8, 17),
        "/mnt/nfs" => rustix::fs::makedev(0, 49),
        _ => return None,
    };
    Some(dev)
}

/// The fixture's `statvfs(3)` answers.
fn usage(point: &Path) -> Option<Usage> {
    let (frsize, blocks, bfree, bavail) = match point.to_str()? {
        "/" => (4096, 5_000_000, 2_000_000, 1_750_000),
        "/sys/fs/cgroup" => (4096, 0, 0, 0),
        "/snap/core20/2318" => (131_072, 497, 0, 0),
        "/boot/efi" => (4096, 130_812, 128_000, 128_000),
        "/mnt/local" => (4096, 488_243_200, 48_824_320, 24_412_160),
        "/mnt/nfs" => (1_048_576, 100_000, 15_000, 15_000),
        _ => return None,
    };
    Some(Usage {
        frsize,
        blocks,
        bfree,
        bavail,
    })
}

#[test]
fn mountinfo_is_read_as_gnulib_reads_it() {
    let mounts = fixture();
    let media = mounts
        .iter()
        .find(|m| m.root == "/media")
        .expect("the bind mount");
    assert_eq!(media.point, Path::new("/mnt/media library"));
    assert_eq!(media.source, "/dev/sdb1");
    assert_eq!(media.fs_type, "ext4");
    assert_eq!(media.dev, rustix::fs::makedev(8, 17));
    let none = mounts.iter().find(|m| m.fs_type == "none").unwrap();
    assert_eq!(none.source, "none");
    assert!(none.dummy());
}

/// A line procfs can't parse is left out, and a mount point of raw
/// non-UTF-8 bytes is kept as its bytes, so its file system shows.
#[test]
fn one_odd_line_hides_no_other_mount() {
    let text = b"28 1 8:2 / / rw shared:1 - ext4 /dev/sda2 rw\n\
        not a mountinfo line\n\
        \n\
        81 28 8:34 / /mnt/no-super-options rw - ext4 /dev/sdd1\n\
        80 28 8:33 / /mnt/caf\xe9 rw shared:2 - ext4 /dev/sdc1 rw\n";
    let mounts = mounts(text);
    assert_eq!(mounts.len(), 2);
    assert_eq!(
        mounts[1].point.as_os_str().as_encoded_bytes(),
        b"/mnt/caf\xe9"
    );
    assert_eq!(mounts[1].source, "/dev/sdc1");
    let usage = |_: &Path| {
        Some(Usage {
            frsize: 1000,
            blocks: 10,
            bfree: 5,
            bavail: 5,
        })
    };
    let rows = rows(&mounts, |_: &Path| None, usage);
    assert_eq!(rows[1].point, "/mnt/caf\u{FFFD}");
}

#[test]
fn mountinfo_is_read_whole_and_capped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mountinfo");
    std::fs::write(&path, b"abc").unwrap();
    assert_eq!(read_capped(&path).unwrap(), b"abc");
    std::assert_matches!(read_capped(&dir.path().join("missing")), Err(_));
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(MOUNTINFO_CAP + 10).unwrap();
    assert_eq!(
        u64::try_from(read_capped(&path).unwrap().len()).unwrap(),
        MOUNTINFO_CAP
    );
}

#[test]
fn the_kernels_octal_escapes_are_undone() {
    assert_eq!(unescape(br"/mnt/a\040b\011c"), b"/mnt/a b\tc");
    assert_eq!(unescape(br"back\134slash"), b"back\\slash");
    // Only `\` and three octal digits, the first 0-3.
    assert_eq!(unescape(br"\400\08x\0"), br"\400\08x\0");
    assert_eq!(unescape(br"end\04"), br"end\04");
    assert_eq!(unescape(br"\101"), b"A");
}

#[test]
fn dummy_remote_and_excluded_follow_gnulib_and_sb_go() {
    let m = |source, fs_type| mount(source, "/x", "/", fs_type, 0);
    for fs_type in [
        "proc", "sysfs", "autofs", "devpts", "mqueue", "none", "ignore",
    ] {
        assert!(m("x", fs_type).dummy(), "{fs_type}");
    }
    assert!(!m("/dev/sda1", "ext4").dummy());
    for fs_type in [
        "tmpfs",
        "overlay",
        "fuse.mergerfs",
        "fuse.rclone",
        "squashfs",
    ] {
        assert!(m("x", fs_type).excluded(), "{fs_type}");
    }
    assert!(!m("x", "devtmpfs").excluded());
    assert!(m("nas:/export", "nfs4").remote());
    assert!(m("-hosts", "autofs").remote());
    assert!(m("//nas/share", "cifs").remote());
    assert!(!m("//nas/share", "ext4").remote());
    assert!(!m("/dev/sda1", "ext4").remote());
}

/// The fixture's choice: dummy and excluded types gone (the snap's
/// squashfs too: difference 46), the bind
/// mount folded into its device's first mount, mountinfo's order.
#[test]
fn df_chooses_one_entry_per_device_in_mount_order() {
    let mounts = fixture();
    assert_eq!(
        points(&chosen(&mounts, device)),
        [
            "/dev",
            "/",
            "/sys/fs/cgroup",
            "/boot/efi",
            "/mnt/local",
            "/mnt/nfs"
        ]
    );
}

#[test]
fn a_later_entry_replaces_an_earlier_one_in_its_place() {
    let dev = |_: &Path| Some(1);
    // A real device beats a pseudo name.
    let list = [
        mount("rootfs", "/a", "/", "ext4", 1),
        mount("/dev/sda1", "/b", "/", "ext4", 1),
        mount("other", "/c", "/", "ext4", 2),
    ];
    let kept = chosen(&list, |p: &Path| {
        Some(if p == Path::new("/c") { 2 } else { 1 })
    });
    assert_eq!(points(&kept), ["/b", "/c"]);
    // A shorter mount point of the same root wins.
    let list = [
        mount("/dev/sda1", "/long/path", "/", "ext4", 1),
        mount("/dev/sda1", "/srv", "/", "ext4", 1),
    ];
    assert_eq!(points(&chosen(&list, dev)), ["/srv"]);
    // ... but not one whose root is deeper.
    let list = [
        mount("/dev/sda1", "/long/path", "/", "ext4", 1),
        mount("/dev/sda1", "/srv", "/data", "ext4", 1),
    ];
    assert_eq!(points(&chosen(&list, dev)), ["/long/path"]);
    // Mounted over the same point from another source.
    let list = [
        mount("/dev/sda1", "/srv", "/", "ext4", 1),
        mount("/dev/sdb1", "/srv", "/", "ext4", 1),
    ];
    let kept = chosen(&list, dev);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].source, "/dev/sdb1");
    // A longer mount point of the same source is dropped.
    let list = [
        mount("/dev/sda1", "/srv", "/", "ext4", 1),
        mount("/dev/sda1", "/srv/again", "/", "ext4", 1),
    ];
    assert_eq!(points(&chosen(&list, dev)), ["/srv"]);
}

#[test]
fn remote_exports_and_unstatable_mounts_are_all_kept() {
    let dev = |_: &Path| Some(1);
    let list = [
        mount("nas:/a", "/mnt/a", "/", "nfs4", 1),
        mount("nas:/b", "/mnt/b", "/", "nfs4", 1),
        mount("nas:/a", "/mnt/a2", "/", "nfs4", 1),
    ];
    // df 9.4 compares /mnt/a2 with the device's latest entry, /mnt/b
    // (its `seen_last`), so all three stay; 8.32 compared it with
    // /mnt/a and dropped it.
    assert_eq!(points(&chosen(&list, dev)), ["/mnt/a", "/mnt/b", "/mnt/a2"]);
    let two = [
        mount("nas:/a", "/mnt/a", "/", "nfs4", 1),
        mount("nas:/a", "/mnt/a2", "/", "nfs4", 1),
    ];
    assert_eq!(points(&chosen(&two, dev)), ["/mnt/a"]);
    let list = [
        mount("/dev/sda1", "/x", "/", "ext4", 1),
        mount("/dev/sda1", "/y", "/", "ext4", 1),
    ];
    assert_eq!(points(&chosen(&list, |_: &Path| None)), ["/x", "/y"]);
    // A relative mount point (another namespace's) is left out.
    let list = [mount("/dev/sda1", "relative", "/", "ext4", 1)];
    assert_eq!(points(&chosen(&list, dev)), [] as [&str; 0]);
}

/// An excluded entry holds its device number, as in df: a later
/// entry on it is compared with it, and both can go.
#[test]
fn an_excluded_entry_still_holds_its_device() {
    let list = [
        mount("tmpfs", "/t", "/", "tmpfs", 9),
        mount("tmpfs", "/t/sub", "/", "ext4", 9),
    ];
    assert_eq!(points(&chosen(&list, |_: &Path| Some(9))), [] as [&str; 0]);
}

#[test]
fn percent_is_dfs_rounded_up() {
    let u = |blocks, bfree, bavail| Usage {
        frsize: 4096,
        blocks,
        bfree,
        bavail,
    };
    assert_eq!(percent(u(100, 50, 50)), Some(50));
    // Reserved blocks: used over used plus available.
    assert_eq!(percent(u(100, 50, 45)), Some(53));
    assert_eq!(percent(u(1000, 999, 999)), Some(1));
    assert_eq!(percent(u(100, 100, 100)), Some(0));
    assert_eq!(percent(u(100, 0, 0)), Some(100));
    assert_eq!(percent(u(0, 0, 0)), None);
    assert_eq!(percent(u(10, 20, 20)), None);
}

/// Checked against coreutils' `numfmt --to=si --round=up`, the same
/// rounding with an upper-case `K`.
#[test]
fn sizes_are_df_hs_si_form() {
    for (bytes, shown) in [
        (0, "0"),
        (999, "999"),
        (1000, "1.0k"),
        (1001, "1.1k"),
        (9_900, "9.9k"),
        (9_901, "10k"),
        (9_999, "10k"),
        (10_000, "10k"),
        (10_001, "11k"),
        (999_000, "999k"),
        (999_001, "1.0M"),
        (99_999_999, "100M"),
        (4_000_000_000, "4.0G"),
        (21_474_836_480, "22G"),
        (500_107_862_016, "501G"),
        (1_000_204_886_016, "1.1T"),
        (u64::MAX, "19E"),
    ] {
        assert_eq!(si_size(bytes), shown, "{bytes}");
    }
}

#[test]
fn the_fixtures_rows_follow_dfs_and_sb_gos_filters() {
    let rows = rows(&fixture(), device, usage);
    let shown: Vec<(&str, u8, &str)> = rows
        .iter()
        .map(|r| (r.point.as_str(), r.percent, r.size.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("/", 64, "21G"),
            ("/boot/efi", 3, "536M"),
            ("/mnt/local", 95, "2.0T"),
            ("/mnt/nfs", 85, "105G"),
        ]
    );
}

/// sb-go's prefix test is on text: `/devices` goes too. A zero-size
/// or unreadable file system, or one df prints `-` for, is left out.
#[test]
fn prefixes_zero_sizes_and_unreadable_ones_are_left_out() {
    let list = [
        mount("/dev/a", "/devices", "/", "ext4", 1),
        mount("/dev/b", "/runner", "/", "ext4", 2),
        mount("/dev/c", "/empty", "/", "ext4", 3),
        mount("/dev/d", "/gone", "/", "ext4", 4),
        mount("/dev/e", "/dash", "/", "ext4", 5),
        mount("/dev/f", "/kept", "/", "ext4", 6),
    ];
    let usage = |point: &Path| {
        let (blocks, bfree) = match point.to_str()? {
            "/empty" => (0, 0),
            "/gone" => return None,
            "/dash" => (10, 20),
            _ => (100, 50),
        };
        Some(Usage {
            frsize: 1000,
            blocks,
            bfree,
            bavail: bfree,
        })
    };
    let rows = rows(&list, |_: &Path| None, usage);
    assert_eq!(
        rows,
        [Row {
            point: "/kept".to_string(),
            percent: 50,
            size: "100k".to_string(),
            bytes: 100_000,
        }]
    );
}

#[test]
fn mount_points_are_made_safe_to_draw() {
    let list = [mount("/dev/a", "/mnt/x\x1b]0;t\x07y", "/", "ext4", 1)];
    let usage = |_: &Path| {
        Some(Usage {
            frsize: 1000,
            blocks: 10,
            bfree: 5,
            bavail: 5,
        })
    };
    assert_eq!(rows(&list, |_: &Path| None, usage)[0].point, "/mnt/xy");
}

fn row(point: &str, percent: u8, size: &str) -> Row {
    Row {
        point: point.to_string(),
        percent,
        size: size.to_string(),
        bytes: 0,
    }
}

/// sb-go's `%-30s%3d%% used out of %4s`, then the bar.
#[test]
fn each_row_is_sb_gos_line_and_its_bar() {
    let plain = Paint::plain();
    let text = render(&[row("/", 64, "21G"), row("/boot/efi", 3, "536M")], &plain).text;
    assert_eq!(
        text,
        format!(
            "/                              64% used out of  21G\n{}{}\n\
             /boot/efi                       3% used out of 536M\n{}{}",
            "█".repeat(32),
            "░".repeat(18),
            "█".repeat(2),
            "░".repeat(48),
        )
    );
    let long = render(&[row(&"/x".repeat(20), 100, "2.0T")], &plain).text;
    assert!(long.starts_with(&format!("{}100% used out of 2.0T\n", "/x".repeat(20))));
    assert_eq!(render(&[], &plain).text, "No valid disk partitions found");
}

/// Below 80 the value colour, below 90 the warning colour, from 90
/// the error colour: motd's built-in blue, yellow and orange (motd
/// decision 5).
#[test]
fn the_levels_colour_the_percent_and_the_bar() {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    let paint = Paint::new(&theme, true);
    let (blue, yellow, orange) = (
        RgbColor(0x58, 0xA6, 0xFF),
        RgbColor(0xD2, 0x99, 0x22),
        RgbColor(0xEC, 0x8E, 0x2C),
    );
    for (percent, text, bar) in [
        (79, blue, Level::Low),
        (80, yellow, Level::High),
        (89, yellow, Level::High),
        (90, orange, Level::Critical),
        (100, orange, Level::Critical),
    ] {
        assert_eq!(
            render(&[row("/", percent, "1.0T")], &paint).text,
            format!(
                "{:<30}{} used out of {}\n{}",
                "/",
                sb_term_ui::style::paint_colour(
                    Some(anstyle::Color::Rgb(text)),
                    true,
                    &format!("{percent:>3}%")
                ),
                paint.value("1.0T"),
                paint.bar(bar, percent, BAR_WIDTH)
            ),
            "{percent}"
        );
    }
}

#[tokio::test]
async fn a_slow_or_failing_read_is_not_available() {
    let plain = Paint::plain();
    let slow = disk_within(Duration::from_millis(50), &plain, || {
        std::thread::sleep(Duration::from_millis(300));
        Ok(Vec::new())
    });
    assert_eq!(slow.await.text, "Not available");
    let failed = disk_within(CHILD_TIMEOUT, &plain, || {
        Err(std::io::Error::other("no mountinfo"))
    });
    assert_eq!(failed.await.text, "Not available");
    let none = disk_within(CHILD_TIMEOUT, &plain, || Ok(Vec::new()));
    assert_eq!(none.await.text, "No valid disk partitions found");
}

#[tokio::test]
async fn a_panic_in_the_read_reaches_the_runner() {
    let job: crate::run::Job = Box::pin(async {
        disk_within(CHILD_TIMEOUT, &Paint::plain(), || panic!("bad read")).await
    });
    let results = crate::run::collect(
        vec![(crate::Section::Disk, job)],
        crate::run::CAP,
        &tokio_util::sync::CancellationToken::new(),
        &crate::redact::Secrets::default(),
    )
    .await;
    assert_eq!(results[0].1.text, "Error: panic occurred (bad read)");
}

/// The host's own mounts (read-only): a line per file system or
/// sb-go's text for none.
#[tokio::test]
async fn the_hosts_disks_are_read() {
    let text = disk_here(&Paint::plain()).await.text;
    assert!(
        text == "No valid disk partitions found" || text.contains("% used out of "),
        "{text}"
    );
}

/// Disk Usage's `--json` value (motd spec, `--json`): each row's mount
/// point, percent, size in bytes and the bar's level.
#[test]
fn the_value_lists_each_mount() {
    let rows = [
        Row {
            bytes: 21_000_000_000,
            ..row("/", 64, "21G")
        },
        Row {
            bytes: 536_000_000,
            ..row("/boot/efi", 85, "536M")
        },
        Row {
            bytes: 1,
            ..row("/full", 90, "1")
        },
    ];
    assert_eq!(
        render(&rows, &Paint::plain()).json,
        crate::Json::Value(json!({"mounts": [
            {"target": "/", "used_percent": 64, "size_bytes": 21_000_000_000_u64, "level": "low"},
            {"target": "/boot/efi", "used_percent": 85, "size_bytes": 536_000_000, "level": "high"},
            {"target": "/full", "used_percent": 90, "size_bytes": 1, "level": "critical"},
        ]}))
    );
    assert_eq!(
        render(&[], &Paint::plain()).json,
        crate::Json::Value(json!({"mounts": []}))
    );
}
