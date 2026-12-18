//! bench's System section (ops spec, "`sb bench`", 1.): each row found
//! the way sb-go's bench.sh finds it (`cmd/bench_script.sh`,
//! `get_system_info`, `check_virt` and `print_system_info`), in process
//! where the script ran a program: `/proc/cpuinfo` for the CPU rows,
//! df's sums for Total Disk, free's figures for RAM and swap, os-release
//! for the OS. The ops spec's Differences list what still differs. The
//! rules are pure functions over [`Facts`]; [`gather`] reads this host.
//! The network rows (IPv4/IPv6, Organization, Location, Region) come with
//! the network part.

use std::ffi::c_long;
use std::path::{Path, PathBuf};
use std::time::Duration;

use procfs::{CpuInfo, FromRead as _, Meminfo, MountEntry};
use sb_cli_core::cancel::CancellationToken;
use sb_cli_core::theme::Role;
use sb_exec::{Cmd, Ending};
use sb_term_ui::{Cell, Table};

use super::label;
use sysinfo::{CpuRefreshKind, RefreshKind, System};

use super::network::{self, Endpoints, Isp, Online};

/// The filesystem types bench.sh's `df -t` lists for Total Disk.
const DF_TYPES: [&str; 8] = [
    "simfs", "ext2", "ext3", "ext4", "btrfs", "xfs", "vfat", "ntfs",
];

/// The limit on each program bench runs (`systemd-detect-virt`, `zpool`;
/// the ops spec's Virtualization row).
const CHILD_TIMEOUT: Duration = Duration::from_secs(5);

/// The limit on reading df's filesystems: a hung one blocks the thread's
/// `statvfs`. motd's 5 s for its disk row (sb-go's `df` limit).
const DISKS_TIMEOUT: Duration = Duration::from_secs(5);

/// What a row shows for a value this host didn't give: nothing, as
/// bench.sh printed an empty variable.
const BLANK: &str = "";

/// What the CPU rows show, as bench.sh reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cpu {
    /// The last `model name` (on ARM, lscpu's `Model name`).
    pub model: String,
    /// How many `processor` entries there are.
    pub cores: usize,
    /// The first `cpu MHz`, as written (on ARM, lscpu's `CPU max MHz`).
    pub mhz: Option<String>,
    /// The last `cache size`.
    pub cache: Option<String>,
    /// `aes` anywhere in the file, any case (`grep -i 'aes'`).
    pub aes: bool,
    /// `vmx` or `svm` anywhere, any case (`grep -Ei 'vmx|svm'`).
    pub virt: bool,
}

/// What bench.sh took from lscpu on ARM, in process: sysinfo's brand
/// (which names the part from `CPU implementer` and `CPU part` as lscpu
/// does) and the largest `cpuinfo_max_freq`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Arm {
    /// sysinfo's name for the CPU part (lscpu's `Model name`).
    pub brand: String,
    /// [`max_mhz`] of the CPUs' `cpuinfo_max_freq` (lscpu's `CPU max MHz`).
    pub max_mhz: Option<String>,
}

/// The CPU rows from `/proc/cpuinfo`'s `text`, parsed by procfs as
/// motd's CPU row is (procfs-core 0.18's `CpuInfo`: each value is the
/// text after the key's colon, trimmed, as bench.sh's `awk -F:` gives
/// it; <https://docs.rs/procfs-core/0.18.0/procfs_core/struct.CpuInfo.html>),
/// and searched whole for AES and virtualization as the script greps it.
/// `arm` is what lscpu gave on ARM.
#[must_use]
pub fn cpu(text: &str, arm: Option<&Arm>) -> Cpu {
    let info = CpuInfo::from_read(text.as_bytes()).ok();
    let blocks = info.as_ref().map_or(0, CpuInfo::num_cores);
    // `awk '/^processor/ {core++}'`: procfs makes one empty entry of a
    // file without any.
    let cores = text
        .lines()
        .filter(|line| line.starts_with("processor"))
        .count();
    let field = |index: usize, name: &str| {
        info.as_ref()
            .and_then(|info| info.get_field(index, name))
            .map(str::to_owned)
    };
    let last = |name: &str| (0..blocks).rev().find_map(|index| field(index, name));
    let first_mhz = (0..blocks).find_map(|index| field(index, "cpu MHz"));
    let lower = text.to_ascii_lowercase();
    let (model, mhz) = match arm {
        Some(arm) => (arm.brand.clone(), arm.max_mhz.clone().or(first_mhz)),
        None => (last("model name").unwrap_or_default(), first_mhz),
    };
    Cpu {
        model,
        cores,
        mhz: mhz.filter(|mhz| !mhz.is_empty()),
        cache: last("cache size").filter(|cache| !cache.is_empty()),
        aes: lower.contains("aes"),
        virt: lower.contains("vmx") || lower.contains("svm"),
    }
}

/// lscpu's `CPU max MHz` from each CPU's `cpuinfo_max_freq` (kHz): the
/// largest, with lscpu's four decimals; none without cpufreq. Why not
/// sysinfo's `Cpu::frequency`: it reads `scaling_cur_freq`, the current
/// frequency (sysinfo 0.40.0 `src/unix/linux/cpu.rs`,
/// `get_cpu_frequency`); procfs has no cpufreq reader.
#[must_use]
pub fn max_mhz(khz: &[u64]) -> Option<String> {
    let max = khz.iter().copied().max()?;
    Some(format!("{}.{:03}0", max / 1000, max % 1000))
}

/// A size and how much of it is used, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// The size.
    pub total: u64,
    /// How much of it is used.
    pub used: u64,
}

impl Usage {
    fn plus(self, other: Usage) -> Usage {
        Usage {
            total: self.total.saturating_add(other.total),
            used: self.used.saturating_add(other.used),
        }
    }
}

/// One mounted filesystem as df reads it: `stat`'s `st_dev` of its mount
/// point and `statvfs`'s counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mounted {
    /// The mount point's device; none when it couldn't be looked at.
    pub dev: Option<u64>,
    /// Its type (`ext4`).
    pub file_system: String,
    /// `f_blocks`: its size in `frsize` units.
    pub blocks: u64,
    /// `f_bfree`: the free units, reserved ones included.
    pub bfree: u64,
    /// `f_frsize`, or `f_bsize` where that is 0 (gnulib's `get_fs_usage`).
    pub frsize: u64,
}

/// `df -t <bench.sh's types> --total`: each listed filesystem once by its
/// mount point's device, as df drops a device's other mounts (coreutils'
/// `filter_mount_list`; a btrfs subvolume has a device of its own, so it
/// counts again, as in df), its size `f_blocks` and its used `f_blocks -
/// f_bfree`, in `f_frsize` units. So reserved blocks aren't used.
#[must_use]
pub fn df_total(mounted: &[Mounted]) -> Usage {
    let mut seen = Vec::new();
    let mut usage = Usage::default();
    for entry in mounted {
        if !DF_TYPES.contains(&entry.file_system.as_str()) {
            continue;
        }
        if let Some(dev) = entry.dev {
            if seen.contains(&dev) {
                continue;
            }
            seen.push(dev);
        }
        usage = usage.plus(Usage {
            total: entry.blocks.saturating_mul(entry.frsize),
            used: entry
                .blocks
                .saturating_sub(entry.bfree)
                .saturating_mul(entry.frsize),
        });
    }
    usage
}

/// `zpool list -o size,allocated -Hp`'s output summed: each line's pool
/// size and allocated bytes, a line that isn't two numbers skipped. Every
/// pool counts; bench.sh passed the whole output to `calc_sum` as one
/// word, so with two pools or more it added nothing (ops spec difference
/// 46).
#[must_use]
pub fn zpool_total(stdout: &str) -> Usage {
    stdout
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let total = fields.next()?.parse().ok()?;
            let used = fields.next()?.parse().ok()?;
            Some(Usage { total, used })
        })
        .fold(Usage::default(), Usage::plus)
}

/// Which procps `free` the release ships: its used memory differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Procps {
    /// procps 3.3, Ubuntu 22.04.
    V3,
    /// procps 4, Ubuntu 24.04 and later.
    V4,
}

/// Total RAM and swap as `free` shows them. procps 4.0.4's
/// `library/meminfo.c`: available is `MemAvailable`, or `MemFree` when
/// that is 0 or above the total; used is total - available, or total -
/// free when that is negative. procps 3.3.17's `proc/sysinfo.c`: used is
/// total - free - cached - buffers, cached being `Cached` plus
/// `SReclaimable`, or total - free when that is negative
/// (<https://gitlab.com/procps-ng/procps/-/blob/v4.0.4/library/meminfo.c>,
/// <https://gitlab.com/procps-ng/procps/-/blob/v3.3.17/proc/sysinfo.c>).
/// Swap's used is total - free in both.
#[must_use]
pub fn memory(info: &Meminfo, procps: Procps) -> (Usage, Usage) {
    let total = info.mem_total;
    let free_used = total.saturating_sub(info.mem_free);
    let used = match procps {
        Procps::V3 => {
            let cache = info.cached.saturating_add(info.s_reclaimable.unwrap_or(0));
            free_used
                .checked_sub(info.buffers)
                .and_then(|left| left.checked_sub(cache))
                .unwrap_or(free_used)
        }
        Procps::V4 => {
            let available = info
                .mem_available
                .filter(|&available| available != 0 && available <= total)
                .unwrap_or(info.mem_free);
            total.checked_sub(available).unwrap_or(free_used)
        }
    };
    let swap = Usage {
        total: info.swap_total,
        used: info.swap_total.saturating_sub(info.swap_free),
    };
    (Usage { total, used }, swap)
}

/// `key`'s value in an os-release style file as bench.sh's `awk -F=`
/// takes it: the first `key=` line's text up to any next `=`, a double
/// quote at either end removed. Why not sysinfo: it has no `PRETTY_NAME`
/// or `DISTRIB_DESCRIPTION` (its `long_os_version` is `Linux (Ubuntu
/// 24.04)`), and it removes every `"`; why not motd's parser: it is
/// motd's own and follows the os-release syntax, not the script's awk.
/// `VERSION_ID` is read here too, from the same file the OS row reads
/// (host's `ubuntu_release` reads it through sysinfo).
#[must_use]
pub fn release_value(text: &str, key: &str) -> Option<String> {
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
    let value = value.split('=').next().unwrap_or_default();
    let value = value.strip_prefix('"').unwrap_or(value);
    Some(value.strip_suffix('"').unwrap_or(value).to_owned())
}

/// The OS row, as bench.sh's `get_opsy`: os-release's `PRETTY_NAME`, else
/// lsb-release's `DISTRIB_DESCRIPTION`, else redhat-release's text, each
/// file asked only when the one before it is missing.
#[must_use]
pub fn os(
    os_release: Option<&str>,
    lsb_release: Option<&str>,
    redhat_release: Option<&str>,
) -> Option<String> {
    match (os_release, lsb_release) {
        (Some(text), _) => release_value(text, "PRETTY_NAME"),
        (None, Some(text)) => release_value(text, "DISTRIB_DESCRIPTION"),
        (None, None) => redhat_release.map(|text| text.trim_end().to_owned()),
    }
}

/// `bytes` in binary units, `KiB` to `TiB`, one decimal, and `0 KiB` for
/// nothing, as bench.sh's `calc_size` (its units are binary; sb names
/// them so, ops spec difference 15). Why not indicatif's `BinaryBytes` or
/// host's `format_bytes`: they start at bytes and print two decimals or
/// go up to EiB.
#[must_use]
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes == 0 {
        return "0 KiB".to_owned();
    }
    // Tenths of the unit, rounded, in integers: no lossy `as` cast.
    let mut divisor: u128 = 1024;
    let mut unit = 0;
    while unit + 1 < UNITS.len() && u128::from(bytes) >= divisor * 1024 {
        divisor *= 1024;
        unit += 1;
    }
    let tenths = (u128::from(bytes) * 10 + divisor / 2) / divisor;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// `<size> (<used> Used)`.
fn usage(usage: Usage) -> String {
    format!("{} ({} Used)", size(usage.total), size(usage.used))
}

/// `count` and its unit, plural unless it is one.
fn counted(count: u64, unit: &str) -> String {
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

/// The uptime as bench.sh's `awk` splits it (whole days, hours, minutes),
/// each unit singular or plural as its number needs (ops spec difference:
/// the script printed `days`, `hour` and `min` whatever the number).
#[must_use]
pub fn uptime(seconds: u64) -> String {
    format!(
        "{}, {}, {}",
        counted(seconds / 86_400, "day"),
        counted(seconds % 86_400 / 3_600, "hour"),
        counted(seconds % 3_600 / 60, "min")
    )
}

/// The load averages as `w` prints them: `<1>, <5>, <15>`, two decimals.
#[must_use]
pub fn load(one: f64, five: f64, fifteen: f64) -> String {
    format!("{one:.2}, {five:.2}, {fifteen:.2}")
}

/// The Virtualization row from `systemd-detect-virt`'s stdout, as
/// bench.sh reads it: an answer other than `none`, upper-cased, whatever
/// the exit code; anything else is `Dedicated`, the script's last word
/// (its other detectors go: ops spec difference 16).
#[must_use]
pub fn virtualization(stdout: &str) -> String {
    let answer = stdout.trim();
    if answer.is_empty() || answer == "none" {
        "Dedicated".to_owned()
    } else {
        answer.to_uppercase()
    }
}

/// Everything the System rows show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub cpu: Cpu,
    /// Total Disk: df's total, the swap and the zfs pools; none when the
    /// mounts couldn't be listed in time.
    pub disk: Option<Usage>,
    pub ram: Usage,
    pub swap: Usage,
    /// Seconds since boot.
    pub uptime: Option<u64>,
    /// The 1, 5 and 15 minute load averages.
    pub load: Option<(f64, f64, f64)>,
    pub os: Option<String>,
    /// `uname -m`.
    pub arch: String,
    pub kernel: Option<String>,
    pub congestion: Option<String>,
    pub virtualization: String,
    /// icanhazip on each family, and ipinfo's fields.
    pub online: Online,
    pub isp: Isp,
    /// The network couldn't be checked: the system's CA certificates are
    /// missing (ops spec, decision 44).
    pub ca_missing: bool,
}

/// A two-column row's cells.
fn row(text: &str, value: impl Into<String>) -> [Cell; 2] {
    [label(text), Cell::new(value)]
}

/// `✓ Enabled` in the Ok role, or `✗ Disabled` in the Problem role.
fn enabled(on: bool) -> Cell {
    if on {
        Cell::new("✓ Enabled").role(Role::Ok)
    } else {
        Cell::new("✗ Disabled").role(Role::Problem)
    }
}

/// The System section's rows (bench's ruled layout): bench.sh's rows in
/// its order, CPU Cache left out without a cache size and Total Swap
/// without swap, as the script did.
#[must_use]
pub fn table(facts: &Facts) -> Table {
    table_with(facts, None)
}

/// The section while the network is asked (ops spec, "`sb bench`",
/// Progress): the host's rows as [`table`] shows them, then one
/// `IPv4/IPv6` row with `pending` as its value in place of the network's
/// rows.
#[must_use]
pub fn live_table(facts: &Facts, pending: Cell) -> Table {
    table_with(facts, Some(pending))
}

/// The System rows, the network's or the one pending row.
fn table_with(facts: &Facts, pending: Option<Cell>) -> Table {
    let mut table = super::rows();
    let model = if facts.cpu.model.is_empty() {
        "CPU model not detected"
    } else {
        facts.cpu.model.as_str()
    };
    table.row(row("CPU Model", model));
    // awk's count prints nothing for no `processor` line.
    let count = match facts.cpu.cores {
        0 => String::new(),
        n => n.to_string(),
    };
    let cores = match &facts.cpu.mhz {
        Some(mhz) => format!("{count} @ {mhz} MHz"),
        None => count,
    };
    table.row(row("CPU Cores", cores));
    if let Some(cache) = &facts.cpu.cache {
        table.row(row("CPU Cache", cache.as_str()));
    }
    table.row([label("AES-NI"), enabled(facts.cpu.aes)]);
    table.row([label("VM-x/AMD-V"), enabled(facts.cpu.virt)]);
    table.row(row(
        "Total Disk",
        facts.disk.map_or_else(|| BLANK.to_owned(), usage),
    ));
    table.row(row("Total RAM", usage(facts.ram)));
    if facts.swap.total > 0 {
        table.row(row("Total Swap", usage(facts.swap)));
    }
    let shown = |value: Option<String>| value.unwrap_or_else(|| BLANK.to_owned());
    table.row(row("System Uptime", shown(facts.uptime.map(uptime))));
    table.row(row(
        "Load Average",
        shown(
            facts
                .load
                .map(|(one, five, fifteen)| load(one, five, fifteen)),
        ),
    ));
    table.row(row("OS", shown(facts.os.clone())));
    // `getconf LONG_BIT`: the C `long` sb was built with.
    table.row(row(
        "Arch",
        format!("{} ({} Bit)", facts.arch, c_long::BITS),
    ));
    table.row(row("Kernel", shown(facts.kernel.clone())));
    table.row(row("TCP Congestion Ctrl", shown(facts.congestion.clone())));
    table.row(row("Virtualization", facts.virtualization.as_str()));
    if let Some(pending) = pending {
        table.row([label("IPv4/IPv6"), pending]);
    } else if facts.ca_missing {
        table.row(network::missing_ca_row());
    } else {
        for row in network::rows(facts.online, &facts.isp) {
            table.row(row);
        }
    }
    table
}

/// Where [`gather`] reads this host.
#[derive(Debug, Clone)]
pub struct Sources {
    /// `/proc/cpuinfo`.
    pub cpuinfo: PathBuf,
    /// The directory of `cpu<n>/cpufreq/cpuinfo_max_freq` (ARM).
    pub cpus: PathBuf,
    /// `/proc/meminfo`.
    pub meminfo: PathBuf,
    /// The OS row's files, in bench.sh's order.
    pub os_release: PathBuf,
    pub lsb_release: PathBuf,
    pub redhat_release: PathBuf,
    /// `net.ipv4.tcp_congestion_control`'s file.
    pub congestion: PathBuf,
    /// The programs run: `systemd-detect-virt` and `zpool`.
    pub detect_virt: PathBuf,
    pub zpool: PathBuf,
    /// Lists df's filesystems, within `disks_limit`; none when the
    /// mounts can't be read.
    pub disks: fn() -> Option<Vec<Mounted>>,
    /// How long `disks` may take.
    pub disks_limit: Duration,
    /// The machine (sysinfo's `cpu_arch`, uname's), which decides how
    /// the CPU rows are read: on ARM, lscpu's way.
    pub arch: fn() -> String,
    /// On ARM, the CPU part's name as lscpu gives it ([`Arm::brand`]).
    pub arm_brand: fn() -> String,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            cpuinfo: PathBuf::from("/proc/cpuinfo"),
            cpus: PathBuf::from("/sys/devices/system/cpu"),
            meminfo: PathBuf::from("/proc/meminfo"),
            os_release: PathBuf::from("/etc/os-release"),
            lsb_release: PathBuf::from("/etc/lsb-release"),
            redhat_release: PathBuf::from("/etc/redhat-release"),
            congestion: PathBuf::from("/proc/sys/net/ipv4/tcp_congestion_control"),
            detect_virt: PathBuf::from("systemd-detect-virt"),
            zpool: PathBuf::from("zpool"),
            disks: mounted_disks,
            disks_limit: DISKS_TIMEOUT,
            arch: System::cpu_arch,
            arm_brand: sysinfo_brand,
        }
    }
}

/// sysinfo's name for this host's CPU part, which it takes from
/// cpuinfo's `CPU implementer` and `CPU part` as lscpu does; empty when
/// sysinfo can't read the CPUs.
/// <https://docs.rs/sysinfo/0.40.0/sysinfo/struct.Cpu.html#method.brand>
fn sysinfo_brand() -> String {
    System::new_with_specifics(RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()))
        .inspect_err(|err| tracing::warn!(what = "CPU brand", error = %err, "value not read"))
        .ok()
        .as_ref()
        .and_then(|system| system.cpus().first())
        .map_or_default(|cpu| cpu.brand().to_owned())
}

/// This host's [`Facts`]: [`gather_local`], then [`with_network`].
///
/// # Errors
///
/// As [`gather_local`] and [`with_network`].
pub async fn gather(
    sources: &Sources,
    endpoints: Option<&Endpoints>,
    token: &CancellationToken,
) -> anyhow::Result<Facts> {
    with_network(gather_local(sources, token).await?, endpoints, token).await
}

/// This host's [`Facts`] but the network's, which bench shows at once
/// (ops spec, decision 47): the files and sysinfo on the blocking pool,
/// the mounts there within `disks_limit` (cli-core's `spawn::blocking`,
/// which keeps the run's span), and `zpool` and `systemd-detect-virt`
/// through exec within 5 s each, all run concurrently. A value that can't
/// be read is logged and shown blank.
///
/// # Errors
///
/// When `/proc/meminfo` can't be read, `token` was cancelled
/// (`interrupted`; a hung mount's thread is left behind, as motd's), or a
/// blocking task panicked.
pub async fn gather_local(sources: &Sources, token: &CancellationToken) -> anyhow::Result<Facts> {
    let files = sources.clone();
    // Run the four independent local probes concurrently (`tokio::try_join!`,
    // <https://docs.rs/tokio/1.54.1/tokio/macro.try_join.html>) so a fast
    // `read_host` error cancels the remaining probes immediately.
    let (mut facts, df, pools, virtualization) = tokio::try_join!(
        async { sb_cli_core::spawn::blocking(move || read_host(&files)).await? },
        async { Ok::<_, anyhow::Error>(df_usage(sources.disks, sources.disks_limit, token).await) },
        async { Ok::<_, anyhow::Error>(zpools(&sources.zpool, token).await) },
        async { Ok::<_, anyhow::Error>(detect_virt(&sources.detect_virt, token).await) },
    )?;
    facts.disk = df.map(|df| df.plus(facts.swap).plus(pools));
    facts.virtualization = virtualization;
    if token.is_cancelled() {
        anyhow::bail!("interrupted");
    }
    Ok(facts)
}

/// `facts` with the network's rows: icanhazip and ipinfo at `endpoints`
/// at once (none: no request, offline and no ISP), or the missing CA
/// bundle when no client could be built.
///
/// # Errors
///
/// When `token` was cancelled (`interrupted`).
pub async fn with_network(
    mut facts: Facts,
    endpoints: Option<&Endpoints>,
    token: &CancellationToken,
) -> anyhow::Result<Facts> {
    if let Some(endpoints) = endpoints {
        match tokio::join!(
            network::online(endpoints, token),
            network::isp(endpoints, token)
        ) {
            (Ok(online), Ok(isp)) => (facts.online, facts.isp) = (online, isp),
            _ => facts.ca_missing = true,
        }
    }
    if token.is_cancelled() {
        anyhow::bail!("interrupted");
    }
    Ok(facts)
}

/// df's total from `list` on tokio's blocking pool, given `limit` and
/// stopped by `token`, as motd's `disk_within`
/// (<https://docs.rs/tokio/1.54.1/tokio/time/fn.timeout.html>,
/// <https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.run_until_cancelled>);
/// none past the limit or when cancelled. A panic in `list` goes on up.
async fn df_usage(
    list: fn() -> Option<Vec<Mounted>>,
    limit: Duration,
    token: &CancellationToken,
) -> Option<Usage> {
    let listed = token
        .run_until_cancelled(tokio::time::timeout(
            limit,
            sb_cli_core::spawn::blocking(list),
        ))
        .await?;
    match listed {
        Ok(Ok(mounted)) => mounted.map(|mounted| df_total(&mounted)),
        Ok(Err(join)) => match join.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => None,
        },
        Err(_) => {
            tracing::warn!(limit_ms = limit.as_millis(), "disks not listed in time");
            None
        }
    }
}

/// The mounts of df's listed types on this host (`/proc/self/mounts`).
fn mounted_disks() -> Option<Vec<Mounted>> {
    df_mounts(Path::new("/proc/self/mounts"))
}

/// The mounts of df's listed types in the mounts file `path`, with their
/// device and `statvfs` counts, as df's `filter_mount_list` reads them:
/// only a listed type is looked at, so no FUSE (rclone, mergerfs) or
/// overlay mount gets a `stat` or `statvfs`. The list is procfs's
/// (<https://docs.rs/procfs-core/0.18.0/procfs_core/struct.MountEntry.html>),
/// `\040` undone too, which procfs leaves (procfs-core 0.18.0
/// `unmangle_octal` has tab, newline, backslash and `#`); the device is
/// rustix's `stat` of the mount point, none when it fails (df then keeps
/// the entry), the counts rustix's `statvfs`
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.statvfs.html>). Why not
/// sysinfo's `Disks`: it `stat`s every mount it lists, FUSE ones
/// included, leaves out mounts under `/run`, and its storage refresh
/// gives available, not `f_bfree`. A filesystem `statvfs` fails on is
/// left out, as df leaves it out of its total; a file that can't be read
/// (procfs fails on a line that isn't UTF-8) is none, so Total Disk is
/// blank rather than short. (A mount point holding a literal `\040` is
/// read as a space, procfs having undone `\134` first; its `statvfs`
/// then fails and it is left out.)
fn df_mounts(path: &Path) -> Option<Vec<Mounted>> {
    let entries = Vec::<MountEntry>::from_file(path)
        .inspect_err(|err| tracing::warn!(error = %err, "mounts not listed"))
        .ok()?;
    let mounted = entries
        .into_iter()
        .filter(|entry| DF_TYPES.contains(&entry.fs_vfstype.as_str()))
        .filter_map(|entry| {
            let point = PathBuf::from(entry.fs_file.replace("\\040", " "));
            let stat = rustix::fs::statvfs(&point)
                .inspect_err(|err| {
                    tracing::warn!(mount = %point.display(), error = %err, "statvfs failed");
                })
                .ok()?;
            Some(Mounted {
                dev: rustix::fs::stat(&point).ok().map(|stat| stat.st_dev),
                file_system: entry.fs_vfstype,
                blocks: stat.f_blocks,
                bfree: stat.f_bfree,
                frsize: if stat.f_frsize == 0 {
                    stat.f_bsize
                } else {
                    stat.f_frsize
                },
            })
        })
        .collect();
    Some(mounted)
}

/// The zfs pools' size and allocated bytes from `zpool list`, as bench.sh
/// added them to Total Disk; nothing without zpool or pools.
async fn zpools(program: &Path, token: &CancellationToken) -> Usage {
    let ran = Cmd::new(program.as_os_str())
        .arg("list")
        .arg("-o")
        .arg("size,allocated")
        .arg("-Hp")
        .timeout(CHILD_TIMEOUT)
        .capture(token)
        .await;
    match ran {
        Ok(ran) if ran.outcome.ending == Ending::Exited(0) => zpool_total(&ran.stdout),
        Ok(ran) => {
            tracing::info!(ending = %ran.outcome.ending, "zpool list failed");
            Usage::default()
        }
        Err(err) => {
            tracing::info!(error = %err, cause = %err.cause(), "zpool didn't start");
            Usage::default()
        }
    }
}

/// The files and sysinfo's values.
/// sysinfo's calls: <https://docs.rs/sysinfo/0.40.0/sysinfo/struct.System.html>.
fn read_host(sources: &Sources) -> anyhow::Result<Facts> {
    let logged = |what: &'static str| move |err: &dyn std::fmt::Display| tracing::warn!(what, error = %err, "value not read");
    let arch = (sources.arch)();
    let arm = (arch.starts_with("aarch64") || arch.starts_with("arm")).then(|| Arm {
        brand: (sources.arm_brand)(),
        max_mhz: max_mhz(&max_freqs(&sources.cpus)),
    });
    let cpuinfo = read_file(&sources.cpuinfo, logged("cpuinfo")).unwrap_or_default();
    let os_release = read_file(&sources.os_release, logged("os-release"));
    let procps = os_release
        .as_deref()
        .and_then(|text| release_value(text, "VERSION_ID"))
        .is_some_and(|version| version == "22.04");
    let procps = if procps { Procps::V3 } else { Procps::V4 };
    let meminfo = Meminfo::from_file(&sources.meminfo)
        .map_err(|err| anyhow::anyhow!("reading {}: {err}", sources.meminfo.display()))?;
    let (ram, swap) = memory(&meminfo, procps);
    Ok(Facts {
        cpu: cpu(&cpuinfo, arm.as_ref()),
        disk: None,
        ram,
        swap,
        uptime: System::uptime()
            .inspect_err(|err| logged("uptime")(err))
            .ok(),
        load: System::load_average()
            .inspect_err(|err| logged("load average")(err))
            .ok()
            .map(|avg| (avg.one, avg.five, avg.fifteen)),
        os: if let Some(text) = os_release.as_deref() {
            os(Some(text), None, None)
        } else if let Some(lsb) = read_file(&sources.lsb_release, logged("lsb-release")) {
            os(None, Some(&lsb), None)
        } else {
            let redhat = read_file(&sources.redhat_release, logged("redhat-release"));
            os(None, None, redhat.as_deref())
        },
        arch,
        kernel: System::kernel_version()
            .inspect_err(|err| logged("kernel version")(err))
            .ok(),
        congestion: read_file(&sources.congestion, logged("congestion control"))
            .map(|text| text.trim().to_owned()),
        virtualization: String::new(),
        online: Online::default(),
        isp: Isp::default(),
        ca_missing: false,
    })
}

/// Each `cpu<n>/cpufreq/cpuinfo_max_freq` under `dir`, in kHz.
fn max_freqs(dir: &Path) -> Vec<u64> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix("cpu"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|entry| {
            std::fs::read_to_string(entry.path().join("cpufreq/cpuinfo_max_freq"))
                .ok()?
                .trim()
                .parse()
                .ok()
        })
        .collect()
}

/// A file's text, or none with the error logged.
fn read_file(path: &Path, log: impl Fn(&dyn std::fmt::Display)) -> Option<String> {
    std::fs::read_to_string(path)
        .inspect_err(|err| log(err))
        .ok()
}

/// The Virtualization row: `systemd-detect-virt` within 5 s, stopped by
/// `token`; its stderr is ignored, as the script's `2>/dev/null`.
async fn detect_virt(program: &Path, token: &CancellationToken) -> String {
    match Cmd::new(program.as_os_str())
        .timeout(CHILD_TIMEOUT)
        .capture(token)
        .await
    {
        Ok(ran) => virtualization(&ran.stdout),
        Err(err) => {
            tracing::warn!(error = %err, cause = %err.cause(), "systemd-detect-virt didn't start");
            virtualization(BLANK)
        }
    }
}

#[cfg(test)]
mod tests;
