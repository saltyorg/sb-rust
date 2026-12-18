//! The system sections that read files and syscalls, no children (motd
//! decision 16): Distribution, Kernel, Uptime, Load Averages, Processes,
//! CPU and Memory Usage. /proc is read through procfs
//! (<https://docs.rs/procfs/0.18.0/procfs/>): each `*_here` reads the
//! host's file with procfs's `Current`, and the formatting takes procfs's
//! types, which the tests read from fixtures with `FromRead`
//! (<https://docs.rs/procfs/0.18.0/procfs/trait.FromRead.html>). CPU
//! reads /proc/cpuinfo's text in one pass instead (`Topology::scan`, its
//! "why not procfs").

use serde_json::json;

use crate::Out;
use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use procfs::{Current, LoadAverage, Meminfo, Uptime};

use crate::Paint;
use crate::text::one_line;

/// sb-go's value when a source can't answer (`motd/utils.go`,
/// `ExecCommand`).
pub const NOT_AVAILABLE: &str = "Not available";

/// os-release's two places, in the order freedesktop says to read them
/// (<https://www.freedesktop.org/software/systemd/man/latest/os-release.html>:
/// "/etc/os-release takes precedence over /usr/lib/os-release").
const OS_RELEASE: [&str; 2] = ["/etc/os-release", "/usr/lib/os-release"];

/// This host's os-release text, read once per process from [`OS_RELEASE`].
fn os_release_here() -> Option<&'static str> {
    static TEXT: OnceLock<Option<String>> = OnceLock::new();
    TEXT.get_or_init(|| read_os_release(&OS_RELEASE.map(Path::new)))
        .as_deref()
}

/// Distribution on this host: [`distribution`] of the first os-release
/// that exists.
#[must_use]
pub fn distribution_here() -> Out {
    distribution_out(os_release_here())
}

/// The first of `places` that exists, read with cli-core's 1 MiB cap. A
/// file that exists but can't be read ends the search, as it would for
/// `lsb_release`; the run log says why.
fn read_os_release(places: &[&Path]) -> Option<String> {
    for place in places {
        match sb_cli_core::config::read_small(place) {
            Ok(Some(text)) => return Some(text),
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(file = %place.display(), "os-release not read: {err}");
                return None;
            }
        }
    }
    tracing::warn!("no os-release file");
    None
}

/// Distribution from os-release's text: `PRETTY_NAME (VERSION_CODENAME)`,
/// as sb-go joins `lsb_release -ds` and `-cs` (`motd/info.go:85-93`);
/// without a codename, the name alone; without a name or the file, `Not
/// available`.
/// Its `--json` value `{name, codename}` (the
/// codename `null` when there is none).
#[must_use]
pub fn distribution_out(os_release: Option<&str>) -> Out {
    let Some(text) = os_release else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    // Made safe first, so a value of escapes or spaces alone is absent.
    let shown = |key| {
        os_release_value(text, key)
            .map(|value| one_line(value.as_bytes()))
            .filter(|value| !value.is_empty())
    };
    let Some(name) = shown("PRETTY_NAME") else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    let codename = shown("VERSION_CODENAME");
    let line = match &codename {
        Some(codename) => format!("{name} ({codename})"),
        None => name.clone(),
    };
    Out::value(line, json!({ "name": name, "codename": codename }))
}

/// `key`'s value in os-release's format
/// (<https://www.freedesktop.org/software/systemd/man/latest/os-release.html>,
/// "Syntax"): `KEY=value` lines, `#` comments, a value in double or single
/// quotes or bare, and in double quotes a backslash before `$`, `"`, `\`
/// or `` ` `` standing for that character. The last assignment wins, as
/// a shell's would.
///
/// Why not sysinfo: it exposes neither `PRETTY_NAME` nor
/// `VERSION_CODENAME` (motd spec, Tech Stack, "Considered and not used");
/// Uptime's `VERSION_ID` comes from the same parser, so one reading of
/// the file (with freedesktop's `/usr/lib` fallback) decides both. Why
/// not rs-release 0.1.12: it fails the whole file on a line without `=`
/// and undoes no backslash escapes
/// (<https://docs.rs/rs-release/0.1.12/src/rs_release/lib.rs.html>).
/// Why not `shlex::split` for the value: its double-quote rule is the
/// same, but it splits a bare value at spaces, reads `#` as a comment and
/// gives nothing for an unbalanced quote, where a damaged os-release
/// should still show its text.
fn os_release_value(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name == key {
            found = Some(unquote(value));
        }
    }
    found
}

/// An os-release value without its quotes and escapes.
fn unquote(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some(next @ ('$' | '"' | '\\' | '`')) => out.push(next),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    } else if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        inner.to_string()
    } else {
        value.to_string()
    }
}

/// Kernel on this host: `uname(2)`'s release, as `uname -r` prints it
/// (<https://docs.rs/rustix/1.1.6/rustix/system/fn.uname.html>).
#[must_use]
pub fn kernel_here() -> Out {
    kernel_out(rustix::system::uname().release().to_bytes())
}

/// Kernel from the release bytes, made safe to draw; empty is `Not
/// available`.
/// Its `--json` value `{release}`.
#[must_use]
pub fn kernel_out(release: &[u8]) -> Out {
    let shown = one_line(release);
    if shown.is_empty() {
        Out::error(NOT_AVAILABLE.to_string())
    } else {
        Out::value(shown.clone(), json!({ "release": shown }))
    }
}

/// Which procps formats `uptime -p` on the host's release (motd spec,
/// Uptime: "forms pinned per release"). Ubuntu 22.04 ships procps-ng
/// 3.3.17, whose `sprint_uptime` takes each unit modulo the next
/// (<https://gitlab.com/procps-ng/procps/-/blob/v3.3.17/proc/whattime.c>);
/// 24.04 and 26.04 ship 4.0.4 (Launchpad: `2:4.0.4-4ubuntu3`,
/// `2:4.0.4-9ubuntu1`), whose `procps_uptime_sprint_short` takes each unit
/// out of what is left, only when strictly more is left
/// (<https://gitlab.com/procps-ng/procps/-/blob/v4.0.4/library/uptime.c>).
/// Ubuntu's one patch there (`library_0_days_users`) changes `day` to
/// `days` for zero days, which the short form never prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Procps {
    V3,
    V4,
}

impl Procps {
    /// The form for os-release's `VERSION_ID`: 3.3 up to 22.04, 4.0
    /// after it and when the release is unknown (the newest form).
    #[must_use]
    pub fn for_release(version_id: Option<&str>) -> Self {
        let major = version_id
            .and_then(|id| id.split('.').next())
            .and_then(|major| major.parse::<u32>().ok());
        match major {
            Some(major) if major <= 22 => Self::V3,
            _ => Self::V4,
        }
    }
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
const YEAR: u64 = 365 * DAY;
const DECADE: u64 = 10 * YEAR;

/// procps' `uptime -p` line for `uptime`, `up ` included, in `form`.
#[must_use]
pub fn uptime_pretty(uptime: Duration, form: Procps) -> String {
    let secs = uptime.as_secs();
    // [decades, years, weeks, days, hours, minutes], and whether less than
    // a minute is left (procps prints `0 minutes` then).
    let (units, under_a_minute) = match form {
        Procps::V3 => (
            [
                secs / DECADE,
                (secs / YEAR) % 10,
                (secs / WEEK) % 52,
                (secs / DAY) % 7,
                (secs / HOUR) % 24,
                (secs / MINUTE) % 60,
            ],
            // `uptime_secs < 60`: no whole minute yet.
            secs / MINUTE == 0,
        ),
        Procps::V4 => {
            let mut left = uptime;
            let units = [DECADE, YEAR, WEEK, DAY, HOUR, MINUTE].map(|unit| {
                let size = Duration::from_secs(unit);
                if left > size {
                    let count = left.as_secs() / unit;
                    left -= Duration::from_secs(count * unit);
                    count
                } else {
                    0
                }
            });
            (units, left < Duration::from_secs(MINUTE))
        }
    };
    let names = [
        ("decade", "decades"),
        ("year", "years"),
        ("week", "weeks"),
        ("day", "days"),
        ("hour", "hours"),
    ];
    let mut parts: Vec<String> = units
        .iter()
        .zip(names)
        .filter(|(count, _)| **count > 0)
        .map(|(count, (one, many))| format!("{count} {}", if *count > 1 { many } else { one }))
        .collect();
    let minutes = units[5];
    if minutes > 0 || under_a_minute {
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        parts.push(format!("{minutes} {unit}"));
    }
    format!("up {}", parts.join(", "))
}

/// Uptime: procps' text without `up ` in the value colour, as sb-go trims
/// `uptime -p`'s output (`motd/info.go:101-113`; a line of `up ` alone
/// trims to `up` and stays); no uptime is `Not available`.
/// Its `--json` value `{seconds, text}` (whole seconds,
/// and the line's text).
#[must_use]
pub fn uptime_out(uptime: Option<Duration>, form: Procps, paint: &Paint) -> Out {
    let Some(uptime) = uptime else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    let line = uptime_pretty(uptime, form);
    let line = line.trim();
    let text = line.strip_prefix("up ").unwrap_or(line);
    Out::value(
        paint.value(text),
        json!({ "seconds": uptime.as_secs(), "text": text }),
    )
}

/// This host's os-release `VERSION_ID`, which picks Uptime's form and
/// loginctl's JSON option.
#[must_use]
pub fn version_id_here() -> Option<String> {
    os_release_here().and_then(|text| os_release_value(text, "VERSION_ID"))
}

/// Uptime on this host: /proc/uptime, in the form of the host's release.
#[must_use]
pub fn uptime_here(paint: &Paint) -> Out {
    let form = Procps::for_release(version_id_here().as_deref());
    let now = current::<Uptime>("uptime").map(|up| up.uptime_duration());
    uptime_out(now, form, paint)
}

/// The host's `T` from /proc, or none with the reason in the run log.
fn current<T: Current>(name: &str) -> Option<T> {
    T::current()
        .inspect_err(|err| tracing::warn!(file = name, "not read: {err}"))
        .ok()
}

/// Load Averages: sb-go's `1 min: a | 5 min: b | 15 min: c`, the numbers
/// with the two decimals /proc/loadavg prints, in the value colour
/// (`motd/info.go:115-127`).
/// Its `--json` value `{one, five, fifteen}`, the
/// numbers as /proc/loadavg gives them.
#[must_use]
pub fn load_averages_out(load: Option<&LoadAverage>, paint: &Paint) -> Out {
    let Some(load) = load else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    let shown = |value: f32| paint.value(&format!("{value:.2}"));
    let line = format!(
        "1 min: {} | 5 min: {} | 15 min: {}",
        shown(load.one),
        shown(load.five),
        shown(load.fifteen)
    );
    Out::value(
        line,
        json!({
            "one": two_decimals(load.one),
            "five": two_decimals(load.five),
            "fifteen": two_decimals(load.fifteen),
        }),
    )
}

/// `value` to the line's two decimals, as an `f64`: an `f32` widened as
/// it is reads `57.650001525878906` in JSON.
fn two_decimals(value: f32) -> f64 {
    (f64::from(value) * 100.0).round() / 100.0
}

/// Load Averages on this host.
#[must_use]
pub fn load_averages_here(paint: &Paint) -> Out {
    load_averages_out(current::<LoadAverage>("loadavg").as_ref(), paint)
}

/// Processes: `N running processes`, N in the value colour, counted as
/// sb-go counts /proc's numeric entries (`motd/info.go:334-351`).
/// Its `--json` value `{count}`.
#[must_use]
pub fn processes_out(count: Option<usize>, paint: &Paint) -> Out {
    match count {
        Some(count) => Out::value(
            format!("{} running processes", paint.value(&count.to_string())),
            json!({ "count": count }),
        ),
        None => Out::error(NOT_AVAILABLE.to_string()),
    }
}

/// The processes under `root` (a /proc): its entries whose name is a
/// PID, from one listing, as sb-go counts its directory listing. Every
/// entry counts, one that ended while it was read too, and so does a
/// read error (the listing then ends), as procfs's
/// `all_processes_with_root` counted them. Why not that iterator: it
/// opens and closes each `/proc/<pid>` (a `Process` holds its directory),
/// two syscalls and about 3.5 µs a process for a count that needs none;
/// this is its own listing (rustix's `Dir`, which procfs reads with, and
/// its PID test, `i32`'s parse) without the opens
/// (<https://docs.rs/procfs/0.18.0/procfs/process/fn.all_processes_with_root.html>,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html>).
fn count_processes(root: &Path) -> Option<usize> {
    use rustix::fs::{Dir, Mode, OFlags};
    let listing = rustix::fs::openat(
        rustix::fs::CWD,
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .and_then(Dir::read_from);
    let dir = match listing {
        Ok(dir) => dir,
        Err(err) => {
            tracing::warn!("processes not counted: {}: {err}", root.display());
            return None;
        }
    };
    Some(
        dir.filter(|entry| {
            entry.as_ref().map_or(true, |entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_ok_and(|name| name.parse::<i32>().is_ok())
            })
        })
        .count(),
    )
}

/// Processes on this host.
#[must_use]
pub fn processes_here(paint: &Paint) -> Out {
    processes_out(count_processes(Path::new("/proc")), paint)
}

/// CPU: sb-go's model and counts (`motd/info.go:625-773`): the model
/// without its ` N-Core…` tail, then `(C cores, T threads)` with SMT or
/// `(C cores)` without, the numbers in the value colour; with several
/// sockets, one such line each. Sockets are the distinct `physical id`s
/// (at least one); cores are `cpu cores` per socket when given, else the
/// distinct (socket, `core id`) pairs, else the threads; threads are the
/// processors. Without a model name it is `Not available`.
/// Its `--json` value `{model, sockets, cores, threads}`, the
/// cores and threads per socket as the line counts them. `info` is
/// /proc/cpuinfo's text ([`Topology::scan`]).
#[must_use]
pub fn cpu_out(info: Option<&[u8]>, paint: &Paint) -> Out {
    let Some(info) = info else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    let found = Topology::scan(info);
    let threads = found.threads;
    // The ids as text, as sb-go counts them.
    let sockets = found.sockets.len().max(1);
    let cores_per_socket = found
        .cores
        .and_then(|cores| usize::try_from(cores).ok())
        .filter(|&cores| cores > 0);
    let cores = cores_per_socket.map_or_else(
        || {
            let pairs = found.pairs.len();
            if pairs == 0 { threads } else { pairs }
        },
        |per_socket| per_socket * sockets,
    );
    let Some(model) = found
        .model
        .map(model_name)
        .filter(|model| !model.is_empty())
    else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    // sb-go's one-socket and many-socket forms are the same with one
    // socket: the counts per socket, one line per socket.
    let (cores, threads) = (cores / sockets, threads / sockets);
    let counts = if threads > cores {
        format!(
            "({} cores, {} threads)",
            paint.value(&cores.to_string()),
            paint.value(&threads.to_string())
        )
    } else {
        format!("({} cores)", paint.value(&cores.to_string()))
    };
    let line = vec![format!("{model} {counts}"); sockets].join("\n");
    Out::value(
        line,
        json!({ "model": model, "sockets": sockets, "cores": cores, "threads": threads }),
    )
}

/// What the CPU line reads of /proc/cpuinfo, over its processors'
/// blocks.
#[derive(Debug, Default, PartialEq, Eq)]
struct Topology<'a> {
    /// The blocks with a `processor` field.
    threads: usize,
    /// The distinct `physical id`s.
    sockets: HashSet<&'a str>,
    /// The distinct (`physical id`, `core id`) pairs.
    pairs: HashSet<(&'a str, &'a str)>,
    /// The last block's `model name` that has one (sb-go's line scan
    /// keeps the last).
    model: Option<&'a str>,
    /// The last block's `cpu cores` that reads as a number.
    cores: Option<i64>,
}

/// One block's fields the line reads, each the block's last.
#[derive(Debug, Default)]
struct Block<'a> {
    processor: bool,
    physical: Option<&'a str>,
    core: Option<&'a str>,
    model: Option<&'a str>,
    cores: Option<&'a str>,
}

impl<'a> Topology<'a> {
    /// `text` read in one pass as procfs's `CpuInfo` reads it
    /// (<https://docs.rs/procfs-core/0.18.0/src/procfs_core/cpuinfo.rs.html>):
    /// lines as `BufRead::lines` gives them, one that isn't UTF-8
    /// skipped; a block's fields from its first `processor` line on, each
    /// `key: value` split at the first two colons and trimmed, the last
    /// of a key kept; a block ending at an empty line. Why not procfs's
    /// `CpuInfo`: it keeps every field of every processor in maps, then
    /// compares them all to find the common ones, where the line needs
    /// five: 0.8 M instructions at a login on 12 threads, 4 M and 0.5 ms
    /// on many, before Services and Docker start (performance research,
    /// round 5). A test holds the two to the same answers. Nor sysinfo
    /// (in sb through sb-host): its `physical_core_count` is the host's
    /// total, with no socket count and no per-socket `cpu cores`, which
    /// sb-go's line counts by.
    fn scan(text: &'a [u8]) -> Self {
        let mut found = Self::default();
        // procfs's `map`: `Some` at the start and after a field, taken
        // at an empty line, so a second empty line ends no block.
        let mut open = true;
        let mut found_first = false;
        let mut block = Block::default();
        for raw in text.split_inclusive(|&byte| byte == b'\n') {
            let line = match raw.strip_suffix(b"\n") {
                Some(line) => line.strip_suffix(b"\r").unwrap_or(line),
                None => raw,
            };
            let Ok(line) = std::str::from_utf8(line) else {
                continue;
            };
            if line.is_empty() {
                if open {
                    found.add(&std::mem::take(&mut block));
                    open = false;
                    found_first = false;
                }
                continue;
            }
            let mut parts = line.split(':');
            let key = parts.next().unwrap_or_default().trim();
            if !found_first && key == "processor" {
                found_first = true;
            }
            if !found_first {
                continue;
            }
            let Some(value) = parts.next() else {
                continue;
            };
            let value = value.trim();
            open = true;
            match key {
                "processor" => block.processor = true,
                "physical id" => block.physical = Some(value),
                "core id" => block.core = Some(value),
                "model name" => block.model = Some(value),
                "cpu cores" => block.cores = Some(value),
                _ => {}
            }
        }
        if open {
            found.add(&block);
        }
        found
    }

    /// One block's fields counted.
    fn add(&mut self, block: &Block<'a>) {
        self.threads += usize::from(block.processor);
        if let Some(physical) = block.physical {
            self.sockets.insert(physical);
            if let Some(core) = block.core {
                self.pairs.insert((physical, core));
            }
        }
        if block.model.is_some() {
            self.model = block.model;
        }
        if let Some(cores) = block.cores.and_then(|cores| cores.parse::<i64>().ok()) {
            self.cores = Some(cores);
        }
    }
}

/// The model as sb-go shows it: everything from the first ` N-Core` on
/// removed (sb-go's `\s+\d+-Core.*`, with Go's classes written out:
/// `\s` is `[\t\n\f\r ]` and `\d` is `[0-9]` in its RE2 syntax,
/// <https://pkg.go.dev/regexp/syntax>), trimmed and made safe to draw.
fn model_name(raw: &str) -> String {
    let model = core_tail(raw).map_or(raw, |start| &raw[..start]);
    one_line(model.as_bytes())
}

/// Where sb-go's `\s+\d+-Core.*` first matches in `raw`: the start of the
/// first run of Go's white space followed by digits and `-Core`. Matched
/// by hand, the same match as regex's leftmost-first `find` (a test
/// compares them): why not regex, this pattern's compile and
/// `coloured`'s were 1.2 M instructions at each login (the performance
/// pass, 2026-11-20: `sb motd --cpu-info --apt` 19.9 → 18.7 M); nor
/// regex-lite, a crate new to the tree for a few lines.
fn core_tail(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let space = |at: usize| bytes.get(at).is_some_and(|b| b"\t\n\x0c\r ".contains(b));
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut at = 0;
    while at < bytes.len() {
        if !space(at) {
            at += 1;
            continue;
        }
        let start = at;
        while space(at) {
            at += 1;
        }
        let digits = at;
        while digit(at) {
            at += 1;
        }
        if at > digits && bytes[at..].starts_with(b"-Core") {
            return Some(start);
        }
    }
    None
}

/// CPU on this host.
#[must_use]
pub fn cpu_here(paint: &Paint) -> Out {
    let text = std::fs::read("/proc/cpuinfo")
        .inspect_err(|err| tracing::warn!(file = "cpuinfo", "not read: {err}"))
        .ok();
    cpu_out(text.as_deref(), paint)
}

/// Memory Usage: sb-go's `U used, F free, C cached, A available, T total`
/// in GiB with one decimal and `G`, in the value colour
/// (`motd/info.go:849-913`). Cached counts the buffers; available is
/// `MemAvailable`, or free plus cached without it; used is total less
/// available.
/// Its `--json` value in bytes: `{used_bytes, free_bytes,
/// cached_bytes, available_bytes, total_bytes}`.
#[must_use]
pub fn memory_out(info: Option<&Meminfo>, paint: &Paint) -> Out {
    let Some(info) = info else {
        return Out::error(NOT_AVAILABLE.to_string());
    };
    let cached = info.cached.saturating_add(info.buffers);
    let available = info
        .mem_available
        .unwrap_or_else(|| info.mem_free.saturating_add(cached));
    let used = info.mem_total.saturating_sub(available);
    let shown = |bytes: u64| paint.value(&gibibytes(bytes));
    let line = format!(
        "{} used, {} free, {} cached, {} available, {} total",
        shown(used),
        shown(info.mem_free),
        shown(cached),
        shown(available),
        shown(info.mem_total)
    );
    Out::value(
        line,
        json!({
            "used_bytes": used,
            "free_bytes": info.mem_free,
            "cached_bytes": cached,
            "available_bytes": available,
            "total_bytes": info.mem_total,
        }),
    )
}

/// `bytes` in GiB as Go's `%.1fG` prints the exact quotient: rounded to
/// one decimal, a tie to the even digit
/// (<https://pkg.go.dev/strconv#FormatFloat>, which rounds correctly).
/// Integer arithmetic gives the same digits without a float cast.
fn gibibytes(bytes: u64) -> String {
    const GIB: u128 = 1 << 30;
    let scaled = u128::from(bytes) * 10;
    let (mut tenths, rest) = (scaled / GIB, scaled % GIB);
    if rest > GIB / 2 || (rest == GIB / 2 && tenths % 2 == 1) {
        tenths += 1;
    }
    format!("{}.{}G", tenths / 10, tenths % 10)
}

/// Memory Usage on this host.
#[must_use]
pub fn memory_here(paint: &Paint) -> Out {
    memory_out(current::<Meminfo>("meminfo").as_ref(), paint)
}

#[cfg(test)]
mod tests;
