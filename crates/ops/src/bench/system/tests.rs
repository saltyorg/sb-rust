use sb_cli_core::theme::Theme;

use super::*;

/// An `x86_64` `/proc/cpuinfo` of two processors (synthetic, in the
/// kernel's layout), with the `vmx flags` line newer kernels add.
const X86_64: &str = "processor\t: 0\nvendor_id\t: GenuineIntel\nmodel name\t: \
                      Example CPU @ 2.40GHz\ncpu MHz\t\t: 2400.000\ncache size\t: 32768 KB\n\
                      flags\t\t: fpu vme de pse sse2 aes avx vmx\n\
                      vmx flags\t: vnmi preemption_timer\n\nprocessor\t: 1\n\
                      model name\t: Example CPU @ 2.40GHz (later)\ncpu MHz\t\t: 1200.000\n\
                      cache size\t: 1024 KB\nflags\t\t: fpu\n";

/// An `aarch64` `/proc/cpuinfo` (synthetic): `Features`, no model
/// name, cache size or frequency.
const AARCH64: &str = "processor\t: 0\nBogoMIPS\t: 50.00\nFeatures\t: fp asimd evtstrm \
                       aes pmull sha1 sha2 crc32\nCPU implementer\t: 0x41\n\n\
                       processor\t: 1\nBogoMIPS\t: 50.00\nFeatures\t: fp asimd\n";

#[test]
fn x86_64_takes_the_last_model_and_cache_and_the_first_frequency() {
    assert_eq!(
        cpu(X86_64, None),
        Cpu {
            model: "Example CPU @ 2.40GHz (later)".to_owned(),
            cores: 2,
            mhz: Some("2400.000".to_owned()),
            cache: Some("1024 KB".to_owned()),
            aes: true,
            virt: true,
        }
    );
}

#[test]
fn aes_and_virtualization_are_found_anywhere_in_any_case() {
    // As `grep -i`: part of a word counts too.
    let info = cpu("processor\t: 0\nflags\t\t: fpu SVM vaes\n", None);
    assert_eq!((info.aes, info.virt), (true, true));
    let info = cpu("processor\t: 0\nflags\t\t: fpu sse\n", None);
    assert_eq!((info.aes, info.virt), (false, false));
    let info = cpu("processor\t: 0\nflags\t\t: fpu\nvmx flags\t: ept\n", None);
    assert!(info.virt);
}

#[test]
fn arm_takes_lscpus_model_and_maximum_frequency() {
    let arm = Arm {
        brand: "Neoverse-N1".to_owned(),
        max_mhz: Some("3000.0000".to_owned()),
    };
    assert_eq!(
        cpu(AARCH64, Some(&arm)),
        Cpu {
            model: "Neoverse-N1".to_owned(),
            cores: 2,
            mhz: Some("3000.0000".to_owned()),
            cache: None,
            aes: true,
            virt: false,
        }
    );
    // No cpufreq: cpuinfo's frequency, here none.
    let arm = Arm {
        max_mhz: None,
        ..arm
    };
    assert_eq!(cpu(AARCH64, Some(&arm)).mhz, None);
    let with_mhz = format!("{AARCH64}cpu MHz\t: 1000.000\n");
    assert_eq!(cpu(&with_mhz, Some(&arm)).mhz.as_deref(), Some("1000.000"));
}

#[test]
fn nothing_readable_gives_no_cpu_values() {
    assert_eq!(cpu("", None), Cpu::default());
    assert_eq!(
        cpu("processor\t: 0\ncache size\t:   \ncpu MHz\t:\n", None).cache,
        None
    );
    assert_eq!(cpu("processor\t: 0\ncpu MHz\t:\n", None).mhz, None);
}

#[test]
fn the_maximum_frequency_has_lscpus_four_decimals() {
    assert_eq!(max_mhz(&[]), None);
    assert_eq!(
        max_mhz(&[2_000_000, 3_000_500, 1_000_000]).as_deref(),
        Some("3000.5000")
    );
    assert_eq!(max_mhz(&[999]).as_deref(), Some("0.9990"));
}

#[test]
fn max_freqs_reads_each_cpus_cpufreq() {
    let dir = tempfile::tempdir().expect("dir");
    for (name, khz) in [
        ("cpu0", "2000000\n"),
        ("cpu1", "3000000\n"),
        ("cpufreq", "1"),
    ] {
        let freq = dir.path().join(name).join("cpufreq");
        std::fs::create_dir_all(&freq).expect("dir");
        std::fs::write(freq.join("cpuinfo_max_freq"), khz).expect("write");
    }
    std::fs::create_dir_all(dir.path().join("cpu2")).expect("no cpufreq");
    let mut freqs = max_freqs(dir.path());
    freqs.sort_unstable();
    assert_eq!(freqs, [2_000_000, 3_000_000]);
    assert_eq!(max_freqs(&dir.path().join("none")), Vec::<u64>::new());
}

fn mounted(dev: Option<u64>, fs: &str, blocks: u64, bfree: u64) -> Mounted {
    Mounted {
        dev,
        file_system: fs.to_owned(),
        blocks,
        bfree,
        frsize: 4096,
    }
}

#[test]
fn df_counts_each_device_once_and_reserved_blocks_as_free() {
    let list = [
        mounted(Some(1), "ext4", 100, 40),
        // A bind mount of the same filesystem.
        mounted(Some(1), "ext4", 100, 40),
        mounted(Some(2), "xfs", 50, 50),
        // Its device couldn't be looked at: counted, as df keeps it.
        mounted(None, "btrfs", 10, 0),
        mounted(None, "btrfs", 10, 0),
        // Not df's types: zfs (zpool's), a tmpfs, an overlay, FUSE.
        mounted(Some(3), "zfs", 7, 0),
        mounted(Some(4), "tmpfs", 7, 0),
        mounted(Some(5), "overlay", 7, 0),
        mounted(Some(6), "fuse.rclone", 7, 0),
    ];
    assert_eq!(
        df_total(&list),
        Usage {
            total: 170 * 4096,
            used: 80 * 4096,
        }
    );
}

#[test]
fn every_df_type_counts() {
    for fs in DF_TYPES {
        assert_eq!(
            df_total(&[mounted(Some(1), fs, 8, 2)]).used,
            6 * 4096,
            "{fs}"
        );
    }
    assert_eq!(df_total(&[]), Usage::default());
}

#[test]
fn df_mounts_reads_only_dfs_types_with_their_counts() {
    let dir = tempfile::tempdir().expect("dir");
    let spaced = dir.path().join("with space");
    std::fs::create_dir(&spaced).expect("dir");
    let mounts = dir.path().join("mounts");
    std::fs::write(
        &mounts,
        format!(
            "/dev/sda1 {} ext4 rw,relatime 0 0\n\
             /dev/sda2 {} xfs rw 0 0\n\
             rclone {} fuse.rclone rw 0 0\n\
             /dev/sda3 {} ext4 rw 0 0\n",
            dir.path().display(),
            spaced.display().to_string().replace(' ', "\\040"),
            dir.path().join("fuse").display(),
            dir.path().join("gone").display(),
        ),
    )
    .expect("mounts");
    let listed = df_mounts(&mounts).expect("listed");
    // The missing mount point's statvfs fails: left out, as df does.
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert_eq!(listed[0].file_system, "ext4");
    assert_eq!(listed[1].file_system, "xfs");
    // Both directories are on one filesystem: one device, real counts.
    assert!(listed[0].dev.is_some() && listed[0].dev == listed[1].dev);
    assert!(listed[0].blocks > 0 && listed[0].frsize > 0);
    assert_eq!(df_total(&listed).total, listed[0].blocks * listed[0].frsize);
    assert_eq!(df_mounts(&dir.path().join("none")), None);
}

#[test]
fn zpool_sums_each_pools_size_and_allocation() {
    assert_eq!(
        zpool_total("1000\t400\n50\t5\nno pools available\n\n"),
        Usage {
            total: 1050,
            used: 405,
        }
    );
    assert_eq!(zpool_total(""), Usage::default());
    assert_eq!(zpool_total("10\n"), Usage::default());
}

fn meminfo(text: &str) -> Meminfo {
    Meminfo::from_read(text.as_bytes()).expect("meminfo")
}

/// The fields procfs needs, in kB.
const MEMINFO: &str = "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 600 kB\n\
                       Buffers: 50 kB\nCached: 300 kB\nSwapCached: 0 kB\nActive: 0 kB\n\
                       Inactive: 0 kB\nUnevictable: 0 kB\nMlocked: 0 kB\n\
                       SwapTotal: 200 kB\nSwapFree: 150 kB\nDirty: 0 kB\nWriteback: 0 kB\n\
                       AnonPages: 0 kB\nMapped: 0 kB\nShmem: 0 kB\nSlab: 0 kB\n\
                       SReclaimable: 20 kB\nSUnreclaim: 0 kB\nKernelStack: 0 kB\n\
                       PageTables: 0 kB\nNFS_Unstable: 0 kB\nBounce: 0 kB\n\
                       WritebackTmp: 0 kB\nCommitLimit: 0 kB\nCommitted_AS: 0 kB\n\
                       VmallocTotal: 0 kB\nVmallocUsed: 0 kB\nVmallocChunk: 0 kB\n";

#[test]
fn memory_is_free_s_for_each_procps() {
    let info = meminfo(MEMINFO);
    let swap = Usage {
        total: 200 * 1024,
        used: 50 * 1024,
    };
    // procps 4: total - available.
    assert_eq!(
        memory(&info, Procps::V4),
        (
            Usage {
                total: 1000 * 1024,
                used: 400 * 1024,
            },
            swap
        )
    );
    // procps 3.3: total - free - buffers - (cached + reclaimable).
    assert_eq!(memory(&info, Procps::V3).0.used, 530 * 1024);
    assert_eq!(memory(&info, Procps::V3).1, swap);
    // Negative: total - free.
    let info = meminfo(&MEMINFO.replace("Cached: 300 kB", "Cached: 900 kB"));
    assert_eq!(memory(&info, Procps::V3).0.used, 900 * 1024);
    // procps 4: MemAvailable above the total, or 0, is MemFree.
    for available in ["1200", "0"] {
        let info =
            meminfo(&MEMINFO.replace("MemAvailable: 600", &format!("MemAvailable: {available}")));
        assert_eq!(memory(&info, Procps::V4).0.used, 900 * 1024, "{available}");
    }
}

#[test]
fn the_os_is_pretty_name_else_lsb_description() {
    let os_release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nVERSION_ID=\"24.04\"\n";
    assert_eq!(
        os(
            Some(os_release),
            Some("DISTRIB_DESCRIPTION=\"Other\""),
            None
        )
        .as_deref(),
        Some("Ubuntu 24.04.1 LTS")
    );
    assert_eq!(
        os(
            None,
            Some("DISTRIB_ID=Ubuntu\nDISTRIB_DESCRIPTION=\"Ubuntu 22.04.4 LTS\"\n"),
            Some("Other")
        )
        .as_deref(),
        Some("Ubuntu 22.04.4 LTS")
    );
    // A file found decides, even without the key.
    assert_eq!(
        os(Some("NAME=x\n"), Some("DISTRIB_DESCRIPTION=y"), None),
        None
    );
    assert_eq!(
        os(None, None, Some("Rocky Linux release 9.4 (Blue Onyx)\n")).as_deref(),
        Some("Rocky Linux release 9.4 (Blue Onyx)")
    );
    assert_eq!(os(None, None, None), None);
    assert_eq!(
        release_value(os_release, "VERSION_ID").as_deref(),
        Some("24.04")
    );
    // awk -F= takes the text up to the next `=`; unquoted stays as is.
    assert_eq!(release_value("A=b=c\n", "A").as_deref(), Some("b"));
    assert_eq!(release_value("A=plain\n", "A").as_deref(), Some("plain"));
    assert_eq!(release_value("AB=x\n", "A"), None);
}

#[test]
fn sizes_are_binary_from_kib_to_tib_with_one_decimal() {
    assert_eq!(size(0), "0 KiB");
    assert_eq!(size(512), "0.5 KiB");
    assert_eq!(size(1023 * 1024), "1023.0 KiB");
    assert_eq!(size(1024 * 1024), "1.0 MiB");
    assert_eq!(size(1536 * 1024 * 1024), "1.5 GiB");
    assert_eq!(size(3 << 40), "3.0 TiB");
    // No unit past TiB.
    assert_eq!(size(2048 << 40), "2048.0 TiB");
    // Rounded to the nearest tenth.
    assert_eq!(size(1024 * 1024 + 52_429), "1.1 MiB");
    assert_eq!(size(1024 * 1024 + 52_428), "1.0 MiB");
    assert_eq!(size(u64::MAX), "16777216.0 TiB");
}

#[test]
fn uptime_units_are_singular_or_plural_as_their_number_needs() {
    assert_eq!(uptime(0), "0 days, 0 hours, 0 mins");
    assert_eq!(uptime(86_400 + 3_600 + 60), "1 day, 1 hour, 1 min");
    assert_eq!(
        uptime(117 * 86_400 + 20 * 3_600 + 20 * 60 + 59),
        "117 days, 20 hours, 20 mins"
    );
    assert_eq!(uptime(86_399), "0 days, 23 hours, 59 mins");
}

#[test]
fn load_has_two_decimals() {
    assert_eq!(load(0.5, 1.256, 12.0), "0.50, 1.26, 12.00");
}

#[test]
fn virtualization_upper_cases_any_answer_but_none() {
    assert_eq!(virtualization("kvm\n"), "KVM");
    assert_eq!(virtualization("none\n"), "Dedicated");
    assert_eq!(virtualization("  \n"), "Dedicated");
    assert_eq!(virtualization(""), "Dedicated");
}

fn facts() -> Facts {
    Facts {
        cpu: Cpu {
            model: "Example CPU".to_owned(),
            cores: 8,
            mhz: Some("2400.000".to_owned()),
            cache: Some("32768 KB".to_owned()),
            aes: true,
            virt: false,
        },
        disk: Some(Usage {
            total: 100 << 30,
            used: 25 << 30,
        }),
        ram: Usage {
            total: 16 << 30,
            used: 4 << 30,
        },
        swap: Usage {
            total: 2 << 30,
            used: 0,
        },
        uptime: Some(90_061),
        load: Some((0.1, 0.2, 0.3)),
        os: Some("Ubuntu 24.04.1 LTS".to_owned()),
        arch: "x86_64".to_owned(),
        kernel: Some("6.8.0-1-generic".to_owned()),
        congestion: Some("bbr".to_owned()),
        virtualization: "KVM".to_owned(),
        online: Online {
            v4: true,
            v6: false,
        },
        isp: Isp {
            org: Some("AS1 Example".to_owned()),
            city: Some("Falkenstein".to_owned()),
            country: Some("DE".to_owned()),
            region: Some("Saxony".to_owned()),
        },
        ca_missing: false,
    }
}

fn rendered(facts: &Facts) -> String {
    table(facts).render(&Theme::plain(), false, None)
}

#[test]
fn the_table_has_every_row_in_order() {
    let text = rendered(&facts());
    // One 21-wide label column, no rule between rows (ops spec,
    // "Layout").
    assert_eq!(
        text,
        "\
CPU Model            Example CPU
CPU Cores            8 @ 2400.000 MHz
CPU Cache            32768 KB
AES-NI               ✓ Enabled
VM-x/AMD-V           ✗ Disabled
Total Disk           100.0 GiB (25.0 GiB Used)
Total RAM            16.0 GiB (4.0 GiB Used)
Total Swap           2.0 GiB (0 KiB Used)
System Uptime        1 day, 1 hour, 1 min
Load Average         0.10, 0.20, 0.30
OS                   Ubuntu 24.04.1 LTS
Arch                 x86_64 (64 Bit)
Kernel               6.8.0-1-generic
TCP Congestion Ctrl  bbr
Virtualization       KVM
IPv4/IPv6            ✓ Online / ✗ Offline
Organization         AS1 Example
Location             Falkenstein / DE
Region               Saxony"
    );
}

/// Without the CA bundle the network rows are one Problem row with
/// the fix (ops spec, decision 44), the other rows as they were.
#[test]
fn a_missing_ca_bundle_replaces_the_network_rows() {
    let text = rendered(&Facts {
        ca_missing: true,
        ..facts()
    });
    assert!(
        text.ends_with(&format!(
            "\nVirtualization       KVM\nIPv4/IPv6            Not checked: {}",
            sb_cli_core::tls::MISSING_CA
        )),
        "{text}"
    );
}

#[test]
fn rows_without_a_value_are_left_out_or_blank() {
    let facts = Facts {
        cpu: Cpu {
            cores: 8,
            ..Cpu::default()
        },
        swap: Usage::default(),
        disk: None,
        uptime: None,
        load: None,
        os: None,
        kernel: None,
        congestion: None,
        ..facts()
    };
    let text = rendered(&facts);
    assert!(
        text.starts_with("CPU Model            CPU model not detected\n"),
        "{text}"
    );
    assert!(text.contains("\nCPU Cores            8\n"), "{text}");
    let no_cores = Facts {
        cpu: Cpu {
            mhz: Some("1.0".to_owned()),
            ..Cpu::default()
        },
        ..facts.clone()
    };
    // The table trims the cell's leading space.
    assert!(rendered(&no_cores).contains("\nCPU Cores            @ 1.0 MHz\n"));
    assert!(
        text.contains("\nAES-NI               ✗ Disabled\n"),
        "{text}"
    );
    assert!(
        text.contains("\nVM-x/AMD-V           ✗ Disabled\n"),
        "{text}"
    );
    for gone in ["CPU Cache", "Total Swap"] {
        assert!(!text.contains(gone), "{gone}\n{text}");
    }
    for row in [
        "Total Disk",
        "System Uptime",
        "Load Average",
        "OS",
        "Kernel",
        "TCP Congestion Ctrl",
    ] {
        let line = text
            .lines()
            .find(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("{row}\n{text}"));
        // Nothing after the label: the line ends there.
        assert_eq!(line, row, "{row}\n{text}");
    }
}

#[test]
fn enabled_and_disabled_are_coloured_by_role() {
    use sb_cli_core::theme::{Palette, Profile};
    use sb_term_ui::style::paint;
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let text = table(&facts()).render(&theme, true, None);
    assert!(
        text.contains(&paint(&theme, Role::Ok, true, "✓ Enabled")),
        "{text:?}"
    );
    assert!(
        text.contains(&paint(&theme, Role::Problem, true, "✗ Disabled")),
        "{text:?}"
    );
}

/// A stand-in program printing `answer` and exiting `code`.
fn stand_in(dir: &Path, name: &str, answer: &str, code: i32) -> PathBuf {
    let path = dir.join(name);
    sb_cli_core::testing::write_program(
        &path,
        format!("#!/bin/sh\nprintf '{answer}'\nexit {code}\n"),
    );
    path
}

/// Sources in `dir`: the given files, stand-ins, and two mounts.
fn sources(dir: &Path) -> Sources {
    std::fs::write(dir.join("cpuinfo"), X86_64).expect("cpuinfo");
    std::fs::write(dir.join("meminfo"), MEMINFO).expect("meminfo");
    std::fs::write(
        dir.join("os-release"),
        "PRETTY_NAME=\"Ubuntu 22.04.4 LTS\"\nVERSION_ID=\"22.04\"\n",
    )
    .expect("os-release");
    std::fs::write(dir.join("cc"), "cubic\n").expect("cc");
    Sources {
        cpuinfo: dir.join("cpuinfo"),
        cpus: dir.join("no-cpus"),
        meminfo: dir.join("meminfo"),
        os_release: dir.join("os-release"),
        lsb_release: dir.join("no-lsb-release"),
        redhat_release: dir.join("no-redhat-release"),
        congestion: dir.join("cc"),
        detect_virt: stand_in(dir, "systemd-detect-virt", "kvm\\n", 0),
        zpool: stand_in(dir, "zpool", "1000\\t400\\n", 0),
        disks: || {
            Some(vec![Mounted {
                dev: Some(1),
                file_system: "ext4".to_owned(),
                blocks: 10,
                bfree: 4,
                frsize: 1024,
            }])
        },
        disks_limit: DISKS_TIMEOUT,
        // An x86_64 machine whatever the host's, so the CPU rows are
        // the given cpuinfo's: on an ARM host sysinfo's name and
        // cpufreq's maximum would replace them.
        arch: || "x86_64".to_owned(),
        arm_brand: || unreachable!("asked for an ARM CPU's name on x86_64"),
    }
}

#[tokio::test]
async fn gather_reads_the_given_sources_and_sums_total_disk() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let facts = gather(&sources(dir.path()), None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(facts.cpu, cpu(X86_64, None));
    assert_eq!(facts.os.as_deref(), Some("Ubuntu 22.04.4 LTS"));
    // 22.04's procps 3.3 figures.
    assert_eq!(facts.ram.used, 530 * 1024);
    assert_eq!(facts.congestion.as_deref(), Some("cubic"));
    assert_eq!(facts.virtualization, "KVM");
    // df, the swap and the pool.
    assert_eq!(
        facts.disk,
        Some(Usage {
            total: 10 * 1024 + 200 * 1024 + 1000,
            used: 6 * 1024 + 50 * 1024 + 400,
        })
    );
    // This host's own values: present, whatever they are.
    assert!(facts.uptime.is_some_and(|up| up > 0));
    assert!(facts.load.is_some());
    assert_eq!(facts.arch, "x86_64");
    assert!(facts.kernel.is_some_and(|k| !k.is_empty()));
}

/// On ARM the CPU rows are lscpu's, as bench.sh's: sysinfo's name for
/// the part and cpufreq's largest maximum, with cpuinfo's count and
/// flags; whatever machine runs the test.
#[tokio::test]
async fn gather_on_arm_takes_the_parts_name_and_cpufreqs_maximum() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join("aarch64"), AARCH64).expect("cpuinfo");
    for (cpu, khz) in [("cpu0", "2000000\n"), ("cpu1", "3000000\n")] {
        let freq = dir.path().join("cpus").join(cpu).join("cpufreq");
        std::fs::create_dir_all(&freq).expect("cpufreq");
        std::fs::write(freq.join("cpuinfo_max_freq"), khz).expect("max freq");
    }
    let sources = Sources {
        cpuinfo: dir.path().join("aarch64"),
        cpus: dir.path().join("cpus"),
        arch: || "aarch64".to_owned(),
        arm_brand: || "Neoverse-N1".to_owned(),
        ..sources(dir.path())
    };
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(
        facts.cpu,
        Cpu {
            model: "Neoverse-N1".to_owned(),
            cores: 2,
            mhz: Some("3000.0000".to_owned()),
            cache: None,
            aes: true,
            virt: false,
        }
    );
    assert_eq!(facts.arch, "aarch64");
}

#[test]
fn the_default_machine_is_this_hosts() {
    assert_eq!((Sources::default().arch)(), std::env::consts::ARCH);
}

#[tokio::test]
async fn gather_asks_the_network_rows_when_given_endpoints() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let fake =
        crate::testing::NetworkFake::start("ADDRESS\n", r#"{"org":"AS1 Example"}"#).expect("fake");
    let endpoints = fake.endpoints();
    let facts = gather(
        &sources(dir.path()),
        Some(&endpoints),
        &CancellationToken::new(),
    )
    .await
    .expect("gather");
    assert_eq!(facts.online, Online { v4: true, v6: true });
    assert_eq!(facts.isp.org.as_deref(), Some("AS1 Example"));
    let text = rendered(&facts);
    assert!(
        text.contains("\nIPv4/IPv6            ✓ Online / ✓ Online\n"),
        "{text}"
    );
    assert!(!text.contains("ADDRESS"), "{text}");
}

/// The host's facts come first, with no request; the network's rows
/// are added after them (ops spec, decision 47: bench shows the
/// local rows while the network is asked).
#[tokio::test]
async fn the_local_facts_come_before_the_network() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let fake =
        crate::testing::NetworkFake::start("ADDRESS\n", r#"{"org":"AS1 Example"}"#).expect("fake");
    let endpoints = fake.endpoints();
    let token = CancellationToken::new();
    let local = gather_local(&sources(dir.path()), &token)
        .await
        .expect("local");
    assert_eq!(local.virtualization, "KVM");
    assert_eq!(local.online, Online::default());
    assert_eq!(local.isp, Isp::default());
    assert_eq!(fake.seen().len(), 0, "no request yet");
    let facts = with_network(local.clone(), Some(&endpoints), &token)
        .await
        .expect("network");
    assert_eq!(facts.online, Online { v4: true, v6: true });
    assert_eq!(facts.isp.org.as_deref(), Some("AS1 Example"));
    assert_eq!(
        Facts {
            online: local.online,
            isp: local.isp.clone(),
            ..facts.clone()
        },
        local
    );
    token.cancel();
    let err = with_network(local, None, &token)
        .await
        .expect_err("cancelled");
    assert_eq!(err.to_string(), "interrupted");
}

#[tokio::test]
async fn missing_sources_are_blank_and_programs_add_nothing() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let given = sources(dir.path());
    let sources = Sources {
        cpuinfo: dir.path().join("none"),
        os_release: dir.path().join("none"),
        congestion: dir.path().join("none"),
        detect_virt: dir.path().join("none"),
        zpool: stand_in(dir.path(), "zpool-fails", "1\\t1\\n", 1),
        ..given.clone()
    };
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(facts.cpu, Cpu::default());
    assert_eq!(facts.os, None);
    // Not 22.04: procps 4's figures.
    assert_eq!(facts.ram.used, 400 * 1024);
    assert_eq!(facts.congestion, None);
    assert_eq!(facts.virtualization, "Dedicated");
    assert_eq!(
        facts.disk,
        Some(Usage {
            total: 10 * 1024 + 200 * 1024,
            used: 6 * 1024 + 50 * 1024,
        })
    );
    let sources = Sources {
        zpool: dir.path().join("no-zpool"),
        detect_virt: stand_in(dir.path(), "virt-none", "none\\n", 1),
        ..sources
    };
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(facts.virtualization, "Dedicated");
    assert_eq!(facts.disk.map(|disk| disk.total), Some(210 * 1024));
    let sources = Sources {
        meminfo: dir.path().join("none"),
        ..given
    };
    let err = gather(&sources, None, &CancellationToken::new())
        .await
        .expect_err("no meminfo");
    assert!(err.to_string().starts_with("reading "), "{err}");
}

#[tokio::test]
async fn this_hosts_files_and_mounts_are_read() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let sources = Sources {
        detect_virt: dir.path().join("none"),
        zpool: dir.path().join("none"),
        ..Sources::default()
    };
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert!(facts.cpu.cores > 0);
    assert!(facts.ram.total > 0 && facts.ram.used <= facts.ram.total);
    assert!(facts.swap.used <= facts.swap.total);
    assert!(facts.disk.is_some());
}

/// The releases of [`hung`] listings, one slot a test: the receiving
/// end of the test's channel, taken by its listing, which waits on it.
/// A slot of its own, so a listing whose thread starts late (after its
/// test ended) can't take another test's.
static RELEASE: [std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>; 2] =
    [const { std::sync::Mutex::new(None) }; 2];

/// A channel for `SLOT`'s [`hung`] listing, whose receiver it waits on
/// until the returned sender drops (`Receiver::recv`'s disconnection,
/// <https://doc.rust-lang.org/std/sync/mpsc/struct.Receiver.html#method.recv>).
/// A test drops it before it returns: tokio's runtime waits for its
/// blocking threads when it shuts down.
fn hang<const SLOT: usize>() -> std::sync::mpsc::Sender<()> {
    let (release, released) = std::sync::mpsc::channel();
    *RELEASE[SLOT]
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(released);
    release
}

/// Mounts that list only once the test lets them (a hung FUSE mount,
/// until [`hang`]'s sender for `SLOT` drops), whatever the scheduler
/// does; a `()` sent instead makes them unreadable (`None`), which no
/// test here needs.
fn hung<const SLOT: usize>() -> Option<Vec<Mounted>> {
    let released = RELEASE[SLOT]
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the test's hang() for this slot");
    match released.recv() {
        Ok(()) => None,
        Err(std::sync::mpsc::RecvError) => Some(vec![mounted(Some(1), "ext4", 1, 0)]),
    }
}

#[tokio::test]
async fn mounts_not_listed_in_time_leave_total_disk_blank() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let sources = Sources {
        disks: hung::<0>,
        disks_limit: Duration::from_millis(20),
        ..sources(dir.path())
    };
    let release = hang::<0>();
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(facts.disk, None);
    drop(release);
    // Mounts that can't be read leave it blank too, not short.
    let sources = Sources {
        disks: || None,
        ..sources
    };
    let facts = gather(&sources, None, &CancellationToken::new())
        .await
        .expect("gather");
    assert_eq!(facts.disk, None);
}

#[tokio::test]
async fn a_cancelled_gather_is_interrupted_without_waiting_for_the_mounts() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let sources = Sources {
        disks: hung::<1>,
        disks_limit: Duration::from_secs(60),
        ..sources(dir.path())
    };
    let token = CancellationToken::new();
    token.cancel();
    let release = hang::<1>();
    // The mounts list only after the sender drops, below: a gather
    // that waited for them would never end, and fails at the bound.
    let err = tokio::time::timeout(Duration::from_secs(5), gather(&sources, None, &token))
        .await
        .expect("the gather ended without waiting for the mounts")
        .expect_err("interrupted");
    assert_eq!(err.to_string(), "interrupted");
    drop(release);
}

/// A change detector (kept as one, the maintainer, 2026-11-26): the
/// host's sources, as sb-go's `cmd/bench_script.sh` reads them (cpus,
/// cpufreq's directory, in place of its lscpu); the tests above use
/// invented ones, so only this sees a path or the disks' limit move.
/// Its last line reads the host's mounts, a smoke test of the default
/// listing.
#[test]
fn the_default_sources_are_the_hosts() {
    let sources = Sources::default();
    assert_eq!(sources.cpuinfo, Path::new("/proc/cpuinfo"));
    assert_eq!(sources.cpus, Path::new("/sys/devices/system/cpu"));
    assert_eq!(sources.meminfo, Path::new("/proc/meminfo"));
    assert_eq!(sources.os_release, Path::new("/etc/os-release"));
    assert_eq!(sources.lsb_release, Path::new("/etc/lsb-release"));
    assert_eq!(sources.redhat_release, Path::new("/etc/redhat-release"));
    assert_eq!(
        sources.congestion,
        Path::new("/proc/sys/net/ipv4/tcp_congestion_control")
    );
    assert_eq!(sources.detect_virt, Path::new("systemd-detect-virt"));
    assert_eq!(sources.zpool, Path::new("zpool"));
    assert_eq!(sources.disks_limit, Duration::from_secs(5));
    assert!((sources.disks)().is_some_and(|listed| !listed.is_empty()));
}

#[test]
fn read_host_uses_first_present_os_file_without_falling_through() {
    let dir = tempfile::tempdir().expect("dir");
    let base = sources(dir.path());
    // Present os-release without PRETTY_NAME decides None (does not fall
    // through to lsb-release).
    std::fs::write(&base.os_release, "NAME=Example\n").expect("os-release");
    std::fs::write(&base.lsb_release, "DISTRIB_DESCRIPTION=\"Fallback OS\"\n").expect("lsb");
    assert_eq!(read_host(&base).expect("host").os, None);

    // Absent os-release falls back to lsb-release (without reading redhat).
    let no_os = Sources {
        os_release: dir.path().join("missing-os"),
        ..base.clone()
    };
    assert_eq!(
        read_host(&no_os).expect("host").os.as_deref(),
        Some("Fallback OS")
    );

    // Absent os-release and lsb-release falls back to redhat-release.
    std::fs::write(&base.redhat_release, "Example Enterprise 9\n").expect("redhat");
    let only_redhat = Sources {
        os_release: dir.path().join("missing-os"),
        lsb_release: dir.path().join("missing-lsb"),
        ..base
    };
    assert_eq!(
        read_host(&only_redhat).expect("host").os.as_deref(),
        Some("Example Enterprise 9")
    );
}
