//! Disk Usage (motd spec, Sections and "Disk Usage, df's rules"; decision
//! 8): the mounts from /proc/self/mountinfo, each line parsed by procfs
//! (<https://docs.rs/procfs/0.18.0/procfs/process/struct.MountInfo.html#method.from_line>),
//! each file system's numbers from `statvfs(3)` and its device from
//! `stat(2)` through rustix
//! (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.statvfs.html>,
//! <https://docs.rs/rustix/1.1.6/rustix/fs/fn.stat.html>), chosen and
//! printed as `df -H -x tmpfs -x overlay -x fuse.mergerfs -x fuse.rclone
//! --output=target,pcent,size` does for sb-go (`motd/info.go:1050-1184`),
//! with `-x squashfs` as well.
//!
//! df's rules are coreutils' and gnulib's, ported as domain logic: the
//! dummy and remote file systems (gnulib `lib/mountlist.c`, `ME_DUMMY`,
//! `ME_REMOTE`), one line per device (coreutils `src/df.c`,
//! `filter_mount_list`, v9.4, which Ubuntu 24.04 ships and 26.04's 9.7
//! keeps; 22.04's 8.32 compares a later entry with a device's first
//! entry rather than its latest, which differs only where a device has
//! three or more entries and one of them is kept beside another), the
//! skipped entries (`get_dev`), the percent (`get_field_values` and the
//! `PCENT_FIELD` case) and `-H`'s sizes (gnulib `lib/human.c`,
//! `human_readable` with `human_autoscale | human_SI`, rounding up):
//! <https://github.com/coreutils/coreutils/blob/v9.4/src/df.c>,
//! <https://github.com/coreutils/gnulib/blob/bb5bb43a/lib/mountlist.c>,
//! <https://github.com/coreutils/gnulib/blob/bb5bb43a/lib/human.c>
//! (coreutils v9.4's gnulib).
//! Why not sysinfo's `Disks`: it gives no `f_bfree`, so df's percent
//! can't be made (motd spec, Tech Stack, "Considered and not used").

use serde_json::json;

use crate::Out;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use procfs::process::MountInfo;

use crate::packages::CHILD_TIMEOUT;
use crate::system::NOT_AVAILABLE;
use crate::text::one_line;
use crate::{Level, Paint};

/// sb-go's `-x` types and squashfs: never shown, never merged with
/// another entry. squashfs is a read-only image, a snap's on Ubuntu, so
/// its row always read 100% used (motd spec, difference 46).
const EXCLUDED: [&str; 5] = [
    "tmpfs",
    "overlay",
    "fuse.mergerfs",
    "fuse.rclone",
    "squashfs",
];

/// gnulib's `ME_DUMMY_0` types.
const DUMMY: [&str; 13] = [
    "autofs",
    "proc",
    "subfs",
    "debugfs",
    "devpts",
    "fusectl",
    "fuse.portal",
    "mqueue",
    "rpc_pipefs",
    "sysfs",
    "devfs",
    "kernfs",
    "ignore",
];

/// The types gnulib's `ME_REMOTE` counts as remote whatever their source.
const REMOTE: [&str; 9] = [
    "acfs",
    "afs",
    "coda",
    "auristorfs",
    "fhgfs",
    "gpfs",
    "ibrix",
    "ocfs2",
    "vxfs",
];

/// The most of /proc/self/mountinfo read: far past a host's mounts.
const MOUNTINFO_CAP: u64 = 8 << 20;

/// sb-go's bar width (`barWidth`).
const BAR_WIDTH: usize = 50;

/// One mountinfo line as df reads it: escapes undone, "none" for a
/// missing source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    pub source: String,
    pub point: PathBuf,
    pub root: String,
    pub fs_type: String,
    /// Its `major:minor`, as `makedev` would make it.
    pub dev: u64,
}

/// What `statvfs` says, in fragment units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Usage {
    pub frsize: u64,
    pub blocks: u64,
    pub bfree: u64,
    pub bavail: u64,
}

impl Mount {
    /// gnulib's `ME_DUMMY` for a mountinfo line (`Bind` is false there).
    fn dummy(&self) -> bool {
        DUMMY.contains(&self.fs_type.as_str()) || self.fs_type == "none"
    }

    /// gnulib's `ME_REMOTE` as coreutils 9.4 builds it.
    fn remote(&self) -> bool {
        self.source.contains(':')
            || self.source == "-hosts"
            || (self.source.starts_with("//")
                && ["smbfs", "smb3", "cifs"].contains(&self.fs_type.as_str()))
            || REMOTE.contains(&self.fs_type.as_str())
    }

    fn excluded(&self) -> bool {
        EXCLUDED.contains(&self.fs_type.as_str())
    }
}

/// A mountinfo field with the kernel's octal escapes undone, as gnulib's
/// `unescape_tab` does: `\` and three octal digits, the first 0-3.
/// Why not procfs: its `MountInfo` keeps the escapes (procfs-core 0.18.0
/// `src/process/mount.rs`, `from_line`).
fn unescape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes.get(i + 1..i + 4).filter(|digits| {
            bytes[i] == b'\\'
                && (b'0'..=b'3').contains(&digits[0])
                && (b'0'..=b'7').contains(&digits[1])
                && (b'0'..=b'7').contains(&digits[2])
        });
        if let Some(digits) = octal {
            out.push((digits[0] - b'0') * 64 + (digits[1] - b'0') * 8 + (digits[2] - b'0'));
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// The mounts df reports on, in mountinfo's order: coreutils'
/// `filter_mount_list`, then `get_dev`'s skips (dummy, excluded and
/// relative entries). `device` is `stat(2)`'s `st_dev` of a mount point,
/// none when it can't be looked at. Of two entries on one device, the
/// later one replaces the earlier, in the earlier one's place, when its
/// source has a `/` and the earlier one's hasn't, when its mount point is
/// shorter and its root no longer, or when it is mounted over the same
/// point from another source; otherwise the later one is dropped. Two
/// remote entries from different sources both stay.
fn chosen(mounts: &[Mount], device: impl Fn(&Path) -> Option<u64>) -> Vec<&Mount> {
    let mut list: Vec<&Mount> = Vec::new();
    // Each device's latest entry in `list` (df 9.4's `seen_last`).
    let mut seen: HashMap<u64, usize> = HashMap::new();
    for mount in mounts {
        let looked_at = if mount.dummy() || mount.excluded() {
            None
        } else {
            device(&mount.point)
        };
        let Some(dev) = looked_at else {
            seen.insert(mount.dev, list.len());
            list.push(mount);
            continue;
        };
        if let Some(&at) = seen.get(&dev) {
            let old = list[at];
            let nearer_root = old.point.as_os_str().len() > mount.point.as_os_str().len();
            let source_below_root = old.root.len() < mount.root.len();
            if mount.remote() && old.remote() && old.source != mount.source {
                // Both kept: explicitly mounted remote exports.
            } else if (mount.source.contains('/') && !old.source.contains('/'))
                || (nearer_root && !source_below_root)
                || (old.source != mount.source && old.point == mount.point)
            {
                list[at] = mount;
                continue;
            } else {
                continue;
            }
        }
        seen.insert(dev, list.len());
        list.push(mount);
    }
    list.retain(|mount| !mount.dummy() && !mount.excluded() && mount.point.is_absolute());
    list
}

/// df's percent: used over used plus available, rounded up, where used is
/// `f_blocks - f_bfree` and available `f_bavail` (coreutils `src/df.c`,
/// `get_field_values` and `PCENT_FIELD`). None where df prints `-`,
/// which sb-go's `Atoi` then skips.
fn percent(usage: Usage) -> Option<u8> {
    let used = usage.blocks.checked_sub(usage.bfree)?;
    let total = used.checked_add(usage.bavail)?;
    if total == 0 {
        return None;
    }
    u8::try_from(used.checked_mul(100)?.div_ceil(total)).ok()
}

/// `bytes` as `df -H` prints a size: gnulib's `human_readable` with
/// `human_autoscale | human_SI` and its default rounding up, on integers
/// (its exact branch): powers of 1000, `k` then `M`, `G`, ...; one
/// decimal below 10. Why not indicatif's `DecimalBytes`, humansize or
/// bytesize: each rounds to nearest with a fixed number of decimals and a
/// `B` (indicatif 0.18.6 `src/format.rs`;
/// <https://docs.rs/humansize/2.1.3/humansize/>,
/// <https://docs.rs/bytesize/2.7.0/bytesize/>), where df rounds up and
/// shows a decimal only below 10.
fn si_size(bytes: u64) -> String {
    const LETTERS: [&str; 11] = ["", "k", "M", "G", "T", "P", "E", "Z", "Y", "R", "Q"];
    const BASE: u64 = 1000;
    let (mut amount, mut tenths, mut rounding) = (bytes, 0_u64, 0_u64);
    let mut exponent = 0;
    let mut decimal = None;
    if amount >= BASE {
        while amount >= BASE && exponent < LETTERS.len() - 1 {
            let r10 = (amount % BASE) * 10 + tenths;
            let r2 = (r10 % BASE) * 2 + (rounding >> 1);
            amount /= BASE;
            tenths = r10 / BASE;
            rounding = if r2 < BASE {
                u64::from(r2 + rounding != 0)
            } else {
                2 + u64::from(BASE < r2 + rounding)
            };
            exponent += 1;
        }
        if amount < 10 {
            if rounding > 0 {
                tenths += 1;
                rounding = 0;
                if tenths == 10 {
                    amount += 1;
                    tenths = 0;
                }
            }
            if amount < 10 {
                decimal = Some(tenths);
                tenths = 0;
                rounding = 0;
            }
        }
    }
    if tenths + rounding > 0 {
        amount += 1;
        if amount == BASE && exponent < LETTERS.len() - 1 {
            exponent += 1;
            amount = 1;
            decimal = Some(0);
        }
    }
    match decimal {
        Some(tenths) => format!("{amount}.{tenths}{}", LETTERS[exponent]),
        None => format!("{amount}{}", LETTERS[exponent]),
    }
}

/// One shown file system: its mount point made safe to draw, df's
/// percent and `-H` size.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    point: String,
    percent: u8,
    size: String,
    /// The size in bytes, for `--json`.
    bytes: u64,
}

/// The rows for `mounts`: df's choice, its usage from `usage` (none for
/// a file system `statvfs` can't read, which df leaves out or reports
/// as an error), no zero-size file system (df's rule without `-a`), and
/// none whose mount point starts with `/dev`, `/sys`, `/proc` or `/run`
/// (sb-go's string test on df's output).
fn rows(
    mounts: &[Mount],
    device: impl Fn(&Path) -> Option<u64>,
    usage: impl Fn(&Path) -> Option<Usage>,
) -> Vec<Row> {
    chosen(mounts, device)
        .into_iter()
        .filter_map(|mount| {
            let point = one_line(mount.point.as_os_str().as_encoded_bytes());
            if ["/dev", "/sys", "/proc", "/run"]
                .iter()
                .any(|prefix| point.starts_with(prefix))
            {
                return None;
            }
            let usage = usage(&mount.point)?;
            if usage.blocks == 0 {
                return None;
            }
            let bytes = usage.blocks.saturating_mul(usage.frsize);
            Some(Row {
                point,
                percent: percent(usage)?,
                size: si_size(bytes),
                bytes,
            })
        })
        .collect()
}

/// Disk Usage's value: sb-go's `%-30s%3d%% used out of %4s` per file
/// system, then its bar on the next line. The percent is in the value
/// colour below 80, the warning colour below 90 and the error colour
/// from 90; the bar is in `progress_bar`'s low, high or critical colour,
/// sb's Ok, Warn and Problem (motd decision 5). No row reads `No valid
/// disk partitions found`.
///
/// Its `--json` value (motd spec, `--json`) is `{mounts: [{target,
/// used_percent, size_bytes, level}]}`, the level `low`, `high` or
/// `critical` as the bar's colour; none is an empty list.
fn render(rows: &[Row], paint: &Paint) -> Out {
    if rows.is_empty() {
        return Out::value(
            "No valid disk partitions found".to_string(),
            json!({ "mounts": [] }),
        );
    }
    let mut mounts = Vec::with_capacity(rows.len());
    let line = rows
        .iter()
        .map(|row| {
            let shown = format!("{:>3}%", row.percent);
            let (percent, level) = match row.percent {
                0..80 => (paint.value(&shown), Level::Low),
                80..90 => (paint.warning(&shown), Level::High),
                _ => (paint.error(&shown), Level::Critical),
            };
            mounts.push(json!({
                "target": row.point,
                "used_percent": row.percent,
                "size_bytes": row.bytes,
                "level": level,
            }));
            let size = paint.value(&format!("{:>4}", row.size));
            format!(
                "{:<30}{percent} used out of {size}\n{}",
                row.point,
                paint.bar(level, row.percent, BAR_WIDTH)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Out::value(line, json!({ "mounts": mounts }))
}

/// The mounts in mountinfo's `text`, as gnulib reads them: each line on
/// its own through procfs's parser, one it can't parse left out (gnulib
/// skips a line its `sscanf` doesn't match), and the escapes undone. The
/// mount point is taken from the line's bytes, as the kernel leaves bytes
/// other than whitespace and `\` raw. Why not procfs's `mountinfo()`: it
/// reads the file as UTF-8 lines and fails on the first that isn't
/// (procfs-core 0.18.0 `src/process/mount.rs`, `from_buf_read`), so one
/// such mount point would hide every disk.
fn mounts(text: &[u8]) -> Vec<Mount> {
    text.split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            // The last field, the super options, is dropped: nothing here
            // reads it, and an overlay's names every layer of its image.
            // The space before it stays, as procfs refuses a line without
            // the field.
            let line = memchr::memrchr(b' ', line).map_or(line, |at| &line[..=at]);
            let info = MountInfo::from_line(&String::from_utf8_lossy(line))
                .inspect_err(|err| tracing::debug!("mountinfo line skipped: {err}"))
                .ok()?;
            let raw_point = line.split(|&byte| byte == b' ').nth(4)?;
            let (major, minor) = info
                .majmin
                .split_once(':')
                .and_then(|(major, minor)| Some((major.parse().ok()?, minor.parse().ok()?)))
                .unwrap_or((0, 0));
            let text =
                |field: &str| String::from_utf8_lossy(&unescape(field.as_bytes())).into_owned();
            Some(Mount {
                source: text(info.mount_source.as_deref().unwrap_or("none")),
                point: PathBuf::from(OsString::from_vec(unescape(raw_point))),
                root: text(&info.root),
                fs_type: text(&info.fs_type),
                dev: rustix::fs::makedev(major, minor),
            })
        })
        .collect()
}

/// `path` read whole up to [`MOUNTINFO_CAP`] (a /proc file says its size
/// is 0, so it is read to its end).
fn read_capped(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MOUNTINFO_CAP)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Disk Usage on this host: mountinfo, then each file system's `stat(2)`
/// and `statvfs(3)`.
pub async fn disk_here(paint: &Paint) -> Out {
    disk_within(CHILD_TIMEOUT, paint, || {
        let text = read_capped(Path::new("/proc/self/mountinfo"))?;
        Ok(rows(&mounts(&text), stat_device, statvfs_usage))
    })
    .await
}

/// `read` run on tokio's blocking pool, as `statvfs` on a hung network
/// mount blocks the thread
/// (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>), and
/// given `limit`, sb-go's 5 s for its `df` child; past it, or when
/// mountinfo can't be read, `Not available`. A panic in `read` reaches
/// the runner, which shows its error line.
async fn disk_within(
    limit: Duration,
    paint: &Paint,
    read: impl FnOnce() -> std::io::Result<Vec<Row>> + Send + 'static,
) -> Out {
    // The run's span goes along (cli-core's `spawn`).
    match tokio::time::timeout(limit, sb_cli_core::spawn::blocking(read)).await {
        Ok(Ok(Ok(rows))) => render(&rows, paint),
        Ok(Ok(Err(err))) => {
            tracing::warn!("mountinfo not read: {err}");
            Out::error(NOT_AVAILABLE.to_string())
        }
        Ok(Err(join)) => match join.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Out::error(NOT_AVAILABLE.to_string()),
        },
        Err(_) => {
            tracing::warn!("disk usage past {} ms", limit.as_millis());
            Out::error(NOT_AVAILABLE.to_string())
        }
    }
}

fn stat_device(point: &Path) -> Option<u64> {
    rustix::fs::stat(point).ok().map(|stat| stat.st_dev)
}

/// gnulib's `get_fs_usage`: the fragment size, or the block size where
/// it is zero. A failure leaves the file system out; one other than
/// EACCES or ENOENT, which df would print, is logged.
fn statvfs_usage(point: &Path) -> Option<Usage> {
    let stat = rustix::fs::statvfs(point)
        .inspect_err(|err| {
            if ![rustix::io::Errno::ACCESS, rustix::io::Errno::NOENT].contains(err) {
                tracing::warn!(mount = %point.display(), "statvfs failed: {err}");
            }
        })
        .ok()?;
    Some(Usage {
        frsize: if stat.f_frsize == 0 {
            stat.f_bsize
        } else {
            stat.f_frsize
        },
        blocks: stat.f_blocks,
        bfree: stat.f_bfree,
        bavail: stat.f_bavail,
    })
}

#[cfg(test)]
mod tests;
