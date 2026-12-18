//! GPU (motd spec, Sections and "GPU names"; decision 2): the display
//! devices from sysfs, named from the host's `/usr/share/misc/pci.ids`
//! as lspci names them, where sb-go parsed `lspci`'s output
//! (`motd/info.go:776-846`).
//!
//! - The devices are `/sys/bus/pci/devices/*` whose `class` is VGA
//!   (0300), 3D (0302) or other display (0380) controller, the three
//!   lspci class names sb-go looked for; their IDs come from `vendor`,
//!   `device` and `revision`, the attributes the kernel documents
//!   (<https://www.kernel.org/doc/Documentation/ABI/testing/sysfs-bus-pci>).
//!   Why not pci-info 0.4.0: it reads /proc/bus/pci's config headers, not
//!   sysfs, its bus parse takes no domain past four hex digits (Intel
//!   VMD's `10000:`), and it names nothing
//!   (<https://docs.rs/crate/pci-info/0.4.0/source/src/enumerators/linux/proc_fs.rs>).
//! - The names follow pciutils v3.7.0
//!   (<https://github.com/pciutils/pciutils/blob/v3.7.0/lib/names.c>,
//!   `format_name_pair`, and `lspci.c`'s `show_terse` for ` (rev xx)` and
//!   its address order).
//! - The parser is sb's own, as domain logic: the pci-ids crate embeds
//!   its own snapshot (+3.4 MB) and `pciids` 0.1.4 has had no release
//!   since 2020 (motd spec, Tech Stack, "Considered and not used").
//!   pciid-parser 0.8.1 does read the host's file, but its `parse_db`
//!   ends at the first line it can't parse and takes invalid UTF-8 as an
//!   I/O error, and its event parser is private, so it can't skip and
//!   count a bad line or replace a bad byte as the spec asks
//!   (<https://docs.rs/crate/pciid-parser/0.8.1/source/src/parser.rs>,
//!   `next_event`; <https://docs.rs/crate/pciid-parser/0.8.1/source/src/lib.rs>,
//!   `mod parser`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufRead as _, Read as _};
use std::path::{Path, PathBuf};

use crate::text::one_line;

/// The most of pci.ids read (motd spec: the file is about 1.4 MB).
const IDS_CAP: u64 = 8 << 20;

/// The most of a sysfs attribute read: the kernel writes `class`,
/// `vendor`, `device` and `revision` as `0x`, six hex digits at most and
/// a newline.
const ATTRIBUTE_CAP: u8 = 64;

/// The display classes, as `class >> 8` (class and subclass).
const DISPLAY: [u32; 3] = [0x0300, 0x0302, 0x0380];

/// sb-go's BMC and server-management adapters, never shown
/// (`motd/info.go:780-790`), matched in its way: anywhere in the shown
/// name, case ignored.
const EXCLUDED: [&str; 9] = [
    "ASPEED",
    "Matrox MGA",
    "Cirrus Logic",
    "XGI",
    "Silicon Motion",
    "Hisilicon",
    "ServerEngines",
    "Nuvoton",
    "Pilot",
];

/// Where GPU reads; the tests point it at a temporary directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    /// sysfs's PCI devices, one directory per address.
    pub devices: PathBuf,
    /// The PCI ID database lspci reads.
    pub ids: PathBuf,
    /// The most of it read.
    pub cap: u64,
}

impl Sources {
    /// This host's: sysfs and Ubuntu's `pci.ids` package.
    #[must_use]
    pub fn system() -> Self {
        Self {
            devices: PathBuf::from("/sys/bus/pci/devices"),
            ids: PathBuf::from("/usr/share/misc/pci.ids"),
            cap: IDS_CAP,
        }
    }
}

/// One display device, as lspci lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Adapter {
    address: String,
    vendor: u16,
    device: u16,
    revision: u8,
}

/// The names pci.ids gives the wanted vendors and their devices, and how
/// many lines it had that pciutils' format doesn't allow.
#[derive(Debug, Default, PartialEq, Eq)]
struct Names<'a> {
    vendors: HashMap<u16, Cow<'a, str>>,
    devices: HashMap<(u16, u16), Cow<'a, str>>,
    malformed: usize,
}

/// GPU on this host.
pub async fn gpu_here() -> String {
    gpu_at(Sources::system()).await
}

/// GPU on this host, and its `--json` value `{devices: [{name}]}`, one
/// per line (motd spec, `--json`); none is `empty`.
pub async fn gpu_here_out() -> crate::Out {
    gpu_out(gpu_here().await)
}

/// The value of GPU's `text`: each line a device's name.
fn gpu_out(text: String) -> crate::Out {
    let devices: Vec<serde_json::Value> = text
        .lines()
        .map(|name| serde_json::json!({ "name": name }))
        .collect();
    crate::Out::value(text, serde_json::json!({ "devices": devices }))
}

/// GPU from `sources`, read on tokio's blocking pool: pci.ids is a large
/// file, and the runtime is current-thread
/// (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>).
/// A panic in the read reaches the runner, which shows its error line.
pub async fn gpu_at(sources: Sources) -> String {
    // The run's span goes along (cli-core's `spawn`).
    match sb_cli_core::spawn::blocking(move || gpu(&sources)).await {
        Ok(value) => value,
        Err(join) => match join.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => String::new(),
        },
    }
}

/// GPU: one line per display device that isn't a BMC's, in address
/// order; empty, so the line is hidden, when there is none (sb-go's
/// rule). pci.ids is read only when there is a device to name; without
/// it every device reads in pciutils' unknown-ID form, and the run log
/// says why.
fn gpu(sources: &Sources) -> String {
    let found = devices(&sources.devices);
    if found.is_empty() {
        return String::new();
    }
    let text = match read_ids(&sources.ids, sources.cap) {
        Ok(text) => Some(text),
        Err(err) => {
            tracing::warn!(file = %sources.ids.display(), "pci.ids not read: {err}");
            None
        }
    };
    let wanted: Vec<u16> = found.iter().map(|device| device.vendor).collect();
    // Only the host's devices are named: Intel's block alone has over
    // 5,000 device lines (performance research, round 5).
    let on_host = |vendor: u16, id: u16| {
        found
            .iter()
            .any(|device| (device.vendor, device.device) == (vendor, id))
    };
    let names = text
        .as_deref()
        .map_or_default(|text| names(text, &wanted, on_host));
    if names.malformed > 0 {
        tracing::warn!(
            file = %sources.ids.display(),
            malformed = names.malformed,
            "pci.ids lines skipped"
        );
    }
    found
        .iter()
        .map(|device| one_line(name(device, &names).as_bytes()))
        .filter(|shown| !excluded(shown))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether sb-go leaves `shown` out (Go's `strings.ToUpper` on both).
fn excluded(shown: &str) -> bool {
    let upper = shown.to_uppercase();
    EXCLUDED
        .iter()
        .any(|bmc| upper.contains(&bmc.to_uppercase()))
}

/// The display devices under `dir`, in lspci's order (domain, bus,
/// device, function); none when sysfs can't be listed. A device whose
/// IDs can't be read is left out.
fn devices(dir: &Path) -> Vec<Adapter> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::warn!(dir = %dir.display(), "PCI devices not listed: {err}");
            return Vec::new();
        }
    };
    let mut found: Vec<Adapter> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let class = hex_attribute(&path.join("class"))?;
            if !DISPLAY.contains(&(class >> 8)) {
                return None;
            }
            Some(Adapter {
                address: entry.file_name().to_string_lossy().into_owned(),
                vendor: u16::try_from(hex_attribute(&path.join("vendor"))?).ok()?,
                device: u16::try_from(hex_attribute(&path.join("device"))?).ok()?,
                revision: hex_attribute(&path.join("revision"))
                    .and_then(|revision| u8::try_from(revision).ok())
                    .unwrap_or(0),
            })
        })
        .collect();
    found.sort_by(|a, b| {
        let (ka, kb) = (address_key(&a.address), address_key(&b.address));
        (ka.is_none(), ka, &a.address).cmp(&(kb.is_none(), kb, &b.address))
    });
    found
}

/// A sysfs attribute written as `0x` and hex digits, as the kernel
/// writes `class`, `vendor`, `device` and `revision`.
fn hex_attribute(path: &Path) -> Option<u32> {
    let line = read_attribute(path)?;
    let text = std::str::from_utf8(&line).ok()?;
    let digits = text.trim().strip_prefix("0x")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// The attribute at `path`, up to its newline or its end; none when it
/// can't be read or is longer than [`ATTRIBUTE_CAP`].
///
/// One open, read and close: sysfs gives an attribute whole in the first
/// read, newline included, and `read_until` on a buffer one byte over
/// the cap stops at that newline
/// (<https://doc.rust-lang.org/1.100.0/std/io/trait.BufRead.html#method.read_until>).
/// Why not `std::fs::read_to_string`: it asks for the file's size first
/// (`statx`, which sysfs answers with a page) and reads again until a
/// read returns nothing, five calls where this takes three, for every
/// PCI device's `class` and each display device's IDs (with pci.ids's
/// read below, `motd --gpu` took 8% fewer instructions, 16.7 → 15.4 M,
/// in the performance pass, 2026-12-02).
fn read_attribute(path: &Path) -> Option<Vec<u8>> {
    let over = usize::from(ATTRIBUTE_CAP) + 1;
    let mut line = Vec::with_capacity(over);
    std::io::BufReader::with_capacity(over, std::fs::File::open(path).ok()?)
        .take(u64::from(ATTRIBUTE_CAP) + 1)
        .read_until(b'\n', &mut line)
        .ok()?;
    (line.len() < over).then_some(line)
}

/// A PCI address `dddd:bb:dd.f` as numbers, for lspci's order; none for
/// a name in another form, which then sorts last.
fn address_key(address: &str) -> Option<(u32, u8, u8, u8)> {
    let (domain, rest) = address.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (slot, function) = rest.split_once('.')?;
    Some((
        u32::from_str_radix(domain, 16).ok()?,
        u8::from_str_radix(bus, 16).ok()?,
        u8::from_str_radix(slot, 16).ok()?,
        u8::from_str_radix(function, 16).ok()?,
    ))
}

/// pci.ids whole, as bytes (the parser reads it as UTF-8 with invalid
/// bytes replaced, only where it keeps a name); an error when it can't be
/// read or is over `cap` bytes.
fn read_ids(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    // The buffer sized from the file's length first, as `std::fs::read`
    // sizes it (<https://doc.rust-lang.org/1.100.0/std/fs/fn.read.html>):
    // `take`, which keeps a file grown past the cap out, hides that size
    // from `read_to_end`, which then grew its buffer from a 32-byte probe,
    // a read and a copy each time it grew: 18 reads of pci.ids, now 3.
    let size = file.metadata().map_or(0, |meta| meta.len()).min(cap);
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap {
        return Err(std::io::Error::other(format!("over {cap} bytes")));
    }
    Ok(bytes)
}

/// The vendor lines (`vvvv  name`) of `wanted` and their device lines (a
/// tab, then `dddd  name`) that `keep` keeps, as pciutils' format has
/// them. Comments,
/// blank lines and subsystem lines (two tabs) are skipped, and so is
/// everything from the class section (the first `C ` line) on. A
/// vendor's block ends at the next line at the left margin. A malformed
/// line in a wanted vendor's block, or a malformed line that starts with
/// a wanted vendor's ID, is skipped and counted; the other lines aren't
/// read, so not counted; a device line `keep` drops is still read, so
/// counted alike. A repeated ID keeps its first name. The
/// text is read as UTF-8 with invalid bytes replaced (Unicode whitespace
/// trimmed, as `str::trim`), the same as reading the whole file so:
/// every byte the format's structure is made of is ASCII, which a
/// replacement never touches.
///
/// Why the blocks are found with memmem
/// (<https://docs.rs/memchr/2.8.3/memchr/memmem/fn.find_iter.html>) and
/// not by reading every line: of the file's 35,000 lines or more only
/// the wanted vendors' blocks are kept, and a vendor's block starts at
/// its vendor line, so only lines that start with a wanted ID's first
/// digit are looked at (the maintainer, 2026-11-21). Why not
/// aho-corasick's one pass for every spelling: its ASCII case-insensitive
/// mode drops the packed (Teddy) prefilter
/// (<https://docs.rs/crate/aho-corasick/1.1.5/source/src/util/prefilter.rs>),
/// leaving a pass that stops at every line, and it isn't sb-motd's
/// dependency.
fn names<'a>(text: &'a [u8], wanted: &[u16], keep: impl Fn(u16, u16) -> bool + Copy) -> Names<'a> {
    let mut names = Names::default();
    let starts = vendor_lines(text, wanted);
    let Some(&last) = starts.last() else {
        return names;
    };
    let classes = class_section(&text[..last]);
    for start in starts.into_iter().take_while(|&start| start < classes) {
        block(text, start, &mut names, keep);
    }
    names
}

/// [`names`] keeping every device of `wanted`.
#[cfg(test)]
fn parse<'a>(text: &'a [u8], wanted: &[u16]) -> Names<'a> {
    names(text, wanted, |_, _| true)
}

/// Where each line of `text` that starts with a wanted vendor's ID (in
/// either case, as pciutils' `id_hex` reads hex) starts, in file order.
/// One memmem pass per spelling of the IDs' first digits finds the lines
/// that start with one: a newline and one byte, a needle measured at
/// about half the instructions of a newline and the whole ID, which
/// would need a pass per spelling of its letters.
fn vendor_lines(text: &[u8], wanted: &[u16]) -> Vec<usize> {
    let is_wanted = |start: usize| {
        text.get(start..)
            .and_then(<[u8]>::first_chunk)
            .copied()
            .and_then(hex_id)
            .is_some_and(|id| wanted.contains(&id))
    };
    let mut starts = Vec::new();
    if is_wanted(0) {
        starts.push(0);
    }
    for first in *b"0123456789abcdefABCDEF" {
        let digit = first.to_ascii_lowercase();
        if !wanted
            .iter()
            .any(|&vendor| b"0123456789abcdef"[usize::from(vendor >> 12)] == digit)
        {
            continue;
        }
        let needle = [b'\n', first];
        let found = memchr::memmem::find_iter(text, &needle).map(|at| at + 1);
        starts.extend(found.filter(|&start| is_wanted(start)));
    }
    starts.sort_unstable();
    starts
}

/// Where the class section (its first `C ` line) starts in `head`, as
/// the newline before that line or 0 at the file's start; `usize::MAX`
/// when it doesn't start in `head`.
fn class_section(head: &[u8]) -> usize {
    if head.starts_with(b"C ") {
        return 0;
    }
    memchr::memmem::find(head, b"\nC ").unwrap_or(usize::MAX)
}

/// The block of the line at `start`, which starts with a wanted ID: that
/// vendor's name and its devices' names, up to the next line at the left
/// margin that isn't a comment or blank: another vendor's, a malformed
/// one or the class section's `C ` line. A CR before a newline is
/// whitespace to `id_line`, so CRLF lines read as LF ones.
fn block<'a>(text: &'a [u8], start: usize, names: &mut Names<'a>, keep: impl Fn(u16, u16) -> bool) {
    let text = &text[start..];
    let mut vendor = None;
    let mut from = 0;
    let ends = memchr::memchr_iter(b'\n', text).chain(std::iter::once(text.len()));
    for end in ends {
        let line = &text[from..end];
        from = end + 1;
        let tabs = line.iter().take_while(|&&b| b == b'\t').count();
        let rest = &line[tabs..];
        if tabs > 1 || rest.first() == Some(&b'#') {
            continue;
        }
        let parsed = match id_line(rest) {
            Line::Blank => continue,
            Line::Malformed => None,
            Line::Id(id, tail) => Some((id, tail)),
        };
        match (vendor, tabs, parsed) {
            // The block's own vendor line, the first line.
            (None, _, Some((id, tail))) => {
                vendor = Some(id);
                names.vendors.entry(id).or_insert_with(|| trimmed(tail));
            }
            (None, _, None) => {
                names.malformed += 1;
                return;
            }
            (Some(_), 0, _) => return,
            (Some(vendor), _, Some((device, tail))) => {
                if keep(vendor, device) {
                    names
                        .devices
                        .entry((vendor, device))
                        .or_insert_with(|| trimmed(tail));
                }
            }
            (Some(_), _, None) => names.malformed += 1,
        }
    }
}

/// A vendor or device line past its tab: an ID and the rest of the line,
/// blank (only whitespace), or anything else.
enum Line<'a> {
    Id(u16, &'a [u8]),
    Blank,
    Malformed,
}

/// `rest` as pciutils reads an ID line (`id_hex` and `id_white_p`), from
/// its bytes: four hex digits, a space or tab, then a name that isn't
/// only whitespace. The name's
/// first byte decides in nearly every line; a line whose first byte past
/// the spaces isn't ASCII is read as text to decide.
fn id_line(rest: &[u8]) -> Line<'_> {
    let id = rest
        .first_chunk::<5>()
        .filter(|head| matches!(head[4], b' ' | b'\t'))
        .and_then(|head| head.first_chunk().copied())
        .and_then(hex_id);
    if let Some(id) = id {
        let tail = &rest[4..];
        let named = match tail.iter().find(|&&b| !is_space(b)) {
            Some(b) if b.is_ascii() => true,
            Some(_) => !trimmed(tail).is_empty(),
            None => false,
        };
        if named {
            return Line::Id(id, tail);
        }
    }
    if rest.iter().all(|&b| is_space(b)) || (!rest.is_ascii() && trimmed(rest).is_empty()) {
        Line::Blank
    } else {
        Line::Malformed
    }
}

/// Four hex digits, in either case, as an ID.
fn hex_id(digits: [u8; 4]) -> Option<u16> {
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()
}

/// The ASCII characters `char::is_whitespace` takes (vertical tab too,
/// which `u8::is_ascii_whitespace` doesn't).
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0b | 0x0c | b'\r' | b' ')
}

/// `bytes` as UTF-8 with invalid bytes replaced, trimmed as `str::trim`
/// trims; borrowed when valid, as Ubuntu's file is.
fn trimmed(bytes: &[u8]) -> Cow<'_, str> {
    match String::from_utf8_lossy(bytes) {
        Cow::Borrowed(text) => Cow::Borrowed(text.trim()),
        Cow::Owned(text) => Cow::Owned(text.trim().to_string()),
    }
}

/// lspci's name for `adapter`: `<vendor> <device>`, or pciutils' forms for
/// an unknown ID (`<vendor> Device dddd`, `Device vvvv:dddd`), then
/// ` (rev xx)` when the revision isn't zero.
fn name(adapter: &Adapter, names: &Names<'_>) -> String {
    let (vendor, id) = (adapter.vendor, adapter.device);
    let shown = match (names.vendors.get(&vendor), names.devices.get(&(vendor, id))) {
        (Some(v), Some(d)) => format!("{v} {d}"),
        (Some(v), None) => format!("{v} Device {id:04x}"),
        (None, _) => format!("Device {vendor:04x}:{id:04x}"),
    };
    match adapter.revision {
        0 => shown,
        revision => format!("{shown} (rev {revision:02x})"),
    }
}

#[cfg(test)]
mod tests;
