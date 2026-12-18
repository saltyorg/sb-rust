//! A container's log, read page by page for the log viewer (docker spec,
//! `logs.rs`; tui spec, "Sources"; docs/platform-notes/docker-logs.md).
//!
//! Positions are a nanosecond time plus an ordinal among the entries of
//! that time, counted in the order the daemon sends them (stable across
//! reads, the platform note). The daemon applies `tail` before `since`
//! and `until`, and both of those are one-sided (the note), so:
//! - [`tail`] is the only read with `tail`;
//! - [`older`] reads time windows without `tail`, widened from 60 s;
//! - [`newer`] and [`follow`] start at the newest position's second and
//!   drop what was already shown;
//!
//! and every read filters its window itself. Reads go through bollard's
//! `Docker::logs`
//! (<https://docs.rs/bollard/0.22.0/bollard/struct.Docker.html#method.logs>),
//! with `timestamps` on; the RFC 3339 prefix is parsed with jiff.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::ControlFlow;
use std::time::Duration;

use anyhow::Context as _;
use bollard::container::LogOutput;
use bollard::query_parameters::{LogsOptions, LogsOptionsBuilder};
use futures_util::stream::BoxStream;
use futures_util::{Stream, StreamExt as _};
use jiff::Timestamp;

use crate::connect::Daemon;

/// Where an entry is in a container's log: its time, then its place
/// among the entries of that time, in the daemon's order. The derived
/// order compares the fields as declared: keep `time_ns` first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    /// Nanoseconds since the Unix epoch.
    pub time_ns: i128,
    pub ordinal: u32,
}

/// Which stream an entry came from; a container with a TTY has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogStream {
    Stdout,
    Stderr,
    Tty,
}

/// One log entry: its position, its stream and its bytes as the daemon
/// sent them after the timestamp (a trailing newline kept; a part of a
/// line over 16 KiB has none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub position: Position,
    pub stream: LogStream,
    pub bytes: Vec<u8>,
}

/// A page of [`older`] or [`newer`]: its lines in log order, and whether
/// more lie beyond them in that direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub lines: Vec<LogLine>,
    pub more: bool,
}

/// The size of the parts the daemon stores a long line in (moby's log
/// copier buffer; the platform note).
const PART: usize = 16 * 1024;

/// The most a TTY log's unfinished line is held for its next part's
/// time: one part, its time and the start of the next time fit well
/// within it.
const HELD_MAX: usize = 2 * PART;

/// The entries [`tail`] reads before the page, to tell whether its first
/// one starts a line no entry cut off shares a time with.
const TAIL_EXTRA: usize = 4;

/// The first window of [`older`].
const FIRST_WINDOW: Duration = Duration::from_mins(1);

const NANOS: i128 = 1_000_000_000;

/// How many times a follow counts ordinals for before it forgets the old
/// ones (a follow runs as long as the viewer, a line or more a second).
const COUNTED_TIMES: usize = 4096;

/// How far behind the newest time a follow keeps counting: the parts of a
/// long line, and entries stored a little out of order, come within it.
const COUNTED_SPAN: i128 = 10 * NANOS;

/// Past this, [`older`]'s window goes back to the start at once, rather
/// than doubling on (only when the creation time isn't known).
const LAST_WINDOW: Duration = Duration::from_hours(24 * 30);

/// Turns the daemon's output into lines with positions: the timestamp
/// parsed, the ordinals counted, a TTY line split into its entries.
#[derive(Debug, Default)]
struct Lines {
    /// Entries seen so far per time, for the next ordinal; at most
    /// [`COUNTED_TIMES`], then pruned to the last [`COUNTED_SPAN`] each
    /// time it reaches `prune_at`.
    counts: HashMap<i128, u32>,
    /// The map's size at which it is pruned next: twice its size after
    /// the last prune, [`COUNTED_TIMES`] at least. A log of more than
    /// [`COUNTED_TIMES`] entries in [`COUNTED_SPAN`] (410 lines a second)
    /// would otherwise walk the whole map at every entry, the prune
    /// removing nothing (perf round 5: 61% of a busy follow's
    /// instructions). Why not std's `BTreeMap::split_off`, which would
    /// prune to the span exactly: every entry looks its time up, and a
    /// tree's lookup costs more than a hash's on every line, where the
    /// prune comes once the map has doubled.
    prune_at: usize,
    /// The last parsed time, for an entry without one.
    previous: i128,
    /// The newest parsed time.
    newest: i128,
    /// Cached UTC whole-second prefix (`YYYY-MM-DDTHH:MM:SS`) and its epoch
    /// nanoseconds so bursts within one second parse only fractional digits.
    cached_sec: Option<([u8; 19], i128)>,
    /// A TTY log's bytes after the last newline or part it has given,
    /// kept for the next piece ([`Lines::push_each`]): at most one part
    /// and two times, or [`HELD_MAX`] ([`Lines::give_held_parts`]).
    tty: Vec<u8>,
}

impl Lines {
    /// Pass each line in one piece of the daemon's output to `emit`,
    /// stopping early if `emit` breaks (avoids allocating a 1-element `Vec`
    /// per stdout/stderr frame).
    fn push_each(
        &mut self,
        output: LogOutput,
        mut emit: impl FnMut(LogLine) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        match output {
            LogOutput::StdOut { message } => emit(self.entry(LogStream::Stdout, &message)),
            LogOutput::StdErr { message } => emit(self.entry(LogStream::Stderr, &message)),
            // The daemon sends no stdin in a log.
            LogOutput::StdIn { .. } => ControlFlow::Continue(()),
            // bollard 0.22.0 hands a TTY log on as it reads it, a piece
            // holding several lines or ending inside one (raw framing:
            // `decode_into_stream_string` sets its decoder's `is_tcp`,
            // `src/docker.rs` and `src/read.rs`, fussybeaver/bollard#810;
            // read, not documented, and pinned by the workspace's
            // `=0.22.0`). So the lines are cut here, at each newline, and
            // the bytes after the last are kept for the next piece, or
            // for [`Lines::finish`] at the log's end, as bollard 0.21.1's
            // decoder cut them; their complete 16 KiB parts are given at
            // once ([`Lines::give_held_parts`]). Why not tokio-util's
            // `LinesCodec` or `AnyDelimiterCodec`: both drop the newline,
            // which an entry keeps, and `LinesCodec` wants UTF-8. Why not
            // tokio's `StreamReader` with `read_until`: it needs tokio's
            // `io-util` and tokio-util's `io` features, and a read path
            // for TTY logs apart from `Lines::push_each`. Only the new
            // piece is searched for its last newline: the held bytes have
            // none.
            LogOutput::Console { message } => {
                let held = self.tty.len();
                self.tty.extend_from_slice(&message);
                if let Some(last) = message.iter().rposition(|&b| b == b'\n') {
                    let rest = self.tty.split_off(held + last + 1);
                    let whole = std::mem::replace(&mut self.tty, rest);
                    for line in whole.split_inclusive(|&b| b == b'\n') {
                        for part in tty_parts(line) {
                            if emit(self.entry(LogStream::Tty, part)).is_break() {
                                return ControlFlow::Break(());
                            }
                        }
                    }
                }
                self.give_held_parts(emit)
            }
        }
    }

    /// Give the complete parts of the line still held: a part ends where
    /// the next part's time follows its 16 KiB, so a line that gets no
    /// newline (`\r` progress on a TTY) is shown part by part as the
    /// daemon stores it, and only the last, unfinished part stays held.
    /// Bytes past [`HELD_MAX`] without that framing go out as they are.
    fn give_held_parts(
        &mut self,
        mut emit: impl FnMut(LogLine) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let mut held = std::mem::take(&mut self.tty);
        let mut parts = tty_parts(&held);
        let unfinished = parts.pop().unwrap_or_default();
        for part in parts {
            if emit(self.entry(LogStream::Tty, part)).is_break() {
                return ControlFlow::Break(());
            }
        }
        if unfinished.len() > HELD_MAX {
            return emit(self.entry(LogStream::Tty, unfinished));
        }
        let unfinished = unfinished.len();
        held.drain(..held.len() - unfinished);
        self.tty = held;
        ControlFlow::Continue(())
    }

    /// Collect all lines from one piece of output (tests).
    #[cfg(test)]
    fn push(&mut self, output: LogOutput) -> Vec<LogLine> {
        let mut out = Vec::new();
        let _ = self.push_each(output, |line| {
            out.push(line);
            ControlFlow::Continue(())
        });
        out
    }

    /// The lines still held at the log's end: a TTY log's last line,
    /// which has no newline.
    fn finish(&mut self) -> Vec<LogLine> {
        let rest = std::mem::take(&mut self.tty);
        if rest.is_empty() {
            return Vec::new();
        }
        tty_parts(&rest)
            .into_iter()
            .map(|part| self.entry(LogStream::Tty, part))
            .collect()
    }

    /// One entry, `<RFC 3339 time> <bytes>`. Without a time that parses, it
    /// keeps the previous entry's time, with the next ordinal, and its
    /// bytes whole.
    fn entry(&mut self, stream: LogStream, payload: &[u8]) -> LogLine {
        let (time_ns, bytes) = match self.split_time_cached(payload) {
            Some((time_ns, bytes)) => (time_ns, bytes),
            None => (self.previous, payload),
        };
        self.previous = time_ns;
        self.newest = self.newest.max(time_ns);
        if self.counts.len() >= self.prune_at.max(COUNTED_TIMES) {
            let keep = self.newest - COUNTED_SPAN;
            self.counts.retain(|time, _| *time >= keep);
            self.prune_at = self.counts.len().saturating_mul(2);
        }
        let count = self.counts.entry(time_ns).or_default();
        let ordinal = *count;
        *count += 1;
        LogLine {
            position: Position { time_ns, ordinal },
            stream,
            bytes: bytes.to_vec(),
        }
    }

    /// Like [`split_time`], reusing the cached UTC whole-second prefix so
    /// entries within the same second skip `jiff::Timestamp::from_str`.
    ///
    /// Why not `jiff::Timestamp::from_str` alone: Docker bursts emit hundreds
    /// to thousands of lines per second sharing the same 19-byte extended UTC
    /// second prefix (`YYYY-MM-DDTHH:MM:SS`), and `jiff 1.1.1` provides no
    /// public prefix-caching timestamp parser (`parse_temporal_fraction` is
    /// crate-private). Only extended `YYYY-MM-DDTHH:MM:SS(.frac)?Z` prefixes
    /// (with non-negative epoch seconds and non-leap second `!= 60`) are
    /// cached; every other format falls through to `jiff`.
    fn split_time_cached<'a>(&mut self, payload: &'a [u8]) -> Option<(i128, &'a [u8])> {
        let space = payload.iter().take(40).position(|b| *b == b' ')?;
        let stamp = &payload[..space];
        let rest = &payload[space + 1..];
        if let Some((prefix, sec_ns)) = self.cached_sec
            && stamp.len() >= 20
            && stamp[stamp.len() - 1] == b'Z'
            && stamp[..19] == prefix
        {
            if stamp.len() == 20 {
                return Some((sec_ns, rest));
            }
            if stamp[19] == b'.'
                && let Some(frac) = parse_frac_nanos(&stamp[20..stamp.len() - 1])
            {
                return Some((sec_ns + i128::from(frac), rest));
            }
        }
        let time: Timestamp = std::str::from_utf8(stamp).ok()?.parse().ok()?;
        if is_cacheable_utc_prefix(stamp, time)
            && let Ok(prefix) = <[u8; 19]>::try_from(&stamp[..19])
        {
            self.cached_sec = Some((prefix, i128::from(time.as_second()) * NANOS));
        }
        Some((time.as_nanosecond(), rest))
    }
}

/// Whether `stamp` (already validated by `jiff::Timestamp::from_str`) has the
/// exact extended RFC 3339 UTC shape `YYYY-MM-DDTHH:MM:SS(.frac)?Z` with a
/// non-negative non-leap second, safe to reuse as a 19-byte prefix cache.
fn is_cacheable_utc_prefix(stamp: &[u8], time: Timestamp) -> bool {
    stamp.len() >= 20
        && stamp[stamp.len() - 1] == b'Z'
        && (stamp.len() == 20 || stamp[19] == b'.')
        && stamp[4] == b'-'
        && stamp[7] == b'-'
        && stamp[10] == b'T'
        && stamp[13] == b':'
        && stamp[16] == b':'
        && time.as_nanosecond() >= 0
        && &stamp[17..19] != b"60"
}

/// Parse 1..=9 ASCII fractional second digits into nanoseconds.
fn parse_frac_nanos(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    let mut value: u32 = 0;
    for &byte in digits {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    let scale = 10_u32.pow(9 - u32::try_from(digits.len()).ok()?);
    Some(value * scale)
}

/// The time at the start of `payload` and the bytes after its space.
fn split_time(payload: &[u8]) -> Option<(Timestamp, &[u8])> {
    // An RFC 3339 time with nanoseconds is 30 bytes; a little room for an
    // offset instead of `Z`.
    let space = payload.iter().take(40).position(|b| *b == b' ')?;
    let time = std::str::from_utf8(&payload[..space]).ok()?.parse().ok()?;
    Some((time, &payload[space + 1..]))
}

/// A TTY line's entries: a part of a long line is its time, a space and
/// 16 KiB, followed at once by the next part's time (the platform note).
/// A split is made only where a time follows the 16 KiB.
fn tty_parts(line: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let mut rest = line;
    while let Some((_, bytes)) = split_time(rest) {
        let body = rest.len() - bytes.len();
        let end = body + PART;
        if rest.len() > end && split_time(&rest[end..]).is_some() {
            parts.push(&rest[..end]);
            rest = &rest[end..];
        } else {
            break;
        }
    }
    parts.push(rest);
    parts
}

/// The whole second at or before `time_ns`.
fn floor_secs(time_ns: i128) -> i128 {
    time_ns.div_euclid(NANOS)
}

/// The whole second at or after `time_ns`. Why not `div_ceil`: signed
/// `div_ceil` is unstable (`int_roundings`) on the pinned toolchain.
fn ceil_secs(time_ns: i128) -> i128 {
    -(-time_ns).div_euclid(NANOS)
}

/// A second as the Engine API's `since`/`until`, at least 1 (0 would mean
/// no bound) and at most `i32::MAX`: bollard-stubs' `LogsOptions` has
/// `i32` seconds, so windows past 2038 need a bollard that widens them.
fn api_secs(secs: i128) -> i32 {
    i32::try_from(secs.max(1)).unwrap_or(i32::MAX)
}

fn options() -> LogsOptionsBuilder {
    LogsOptionsBuilder::new()
        .stdout(true)
        .stderr(true)
        .timestamps(true)
}

/// `id`'s log as bollard reads it with `options`, boxed
/// (`StreamExt::boxed`,
/// <https://docs.rs/futures-util/0.3.34/futures_util/stream/trait.StreamExt.html#method.boxed>),
/// so sb-docker alone compiles bollard's and hyper's client under it:
/// sb-tui polls every read, and polling bollard's own stream compiled a
/// copy of that client there (ADR-026's amendment). Not inlined, so
/// no caller's crate gets the wrapper, and with it the stream's code,
/// back.
#[inline(never)]
fn outputs(
    daemon: &Daemon,
    id: &str,
    options: LogsOptions,
) -> BoxStream<'static, Result<LogOutput, bollard::errors::Error>> {
    daemon.docker.logs(id, Some(options)).boxed()
}

/// Read `id`'s log with `options`, giving each line to `keep` until it
/// breaks or the log ends.
async fn read(
    daemon: &Daemon,
    id: &str,
    options: LogsOptions,
    mut keep: impl FnMut(LogLine) -> ControlFlow<()>,
) -> anyhow::Result<()> {
    let mut stream = outputs(daemon, id, options);
    let mut lines = Lines::default();
    while let Some(output) = stream.next().await {
        let output = output.with_context(|| format!("reading the log of {id}"))?;
        if lines.push_each(output, &mut keep).is_break() {
            return Ok(());
        }
    }
    for line in lines.finish() {
        if keep(line).is_break() {
            return Ok(());
        }
    }
    Ok(())
}

/// The last `n` entries of `id`'s log.
///
/// A tail can begin in the middle of entries sharing one time, and would
/// count their ordinals from the wrong one; every other read counts them
/// from the first. So [`TAIL_EXTRA`] entries more are read: when fewer
/// come back, the read is the whole log, counted from its start. Else the
/// page is clean when, on each of its streams, the last of the entries
/// read before it ends a line, and none of them shares a time with the
/// page: nothing cut off can then share a page entry's time either (the
/// daemon sends a log in time order, but for an entry or two stored out of
/// it, the platform note). Otherwise every time the page may share with
/// what was cut off ([`cut_times`]) is read again, in one window, and each
/// such time's entries in the page are numbered after the ones cut off
/// (the daemon's order is stable across reads, the platform note). A long
/// line's parts share its time, and the other stream's lines can come
/// between them, so a cut time need not be the page's first. The second
/// read is a `since` window, which the daemon answers by passing over the
/// whole log: 0.56 s of its CPU on a log at Saltbox's cap, before the
/// first page shows (perf round 5, item 4).
///
/// # Errors
///
/// The daemon's error (its message kept), or a broken stream.
pub async fn tail(daemon: &Daemon, id: &str, n: usize) -> anyhow::Result<Vec<LogLine>> {
    // What the read gave, then only the entries before the page.
    let mut extra = Vec::new();
    let asked = n.saturating_add(TAIL_EXTRA);
    let last = options().tail(&asked.to_string()).build();
    read(daemon, id, last, |line| {
        extra.push(line);
        ControlFlow::Continue(())
    })
    .await?;
    let whole = extra.len() < asked;
    let mut found = extra.split_off(extra.len().saturating_sub(n));
    if whole {
        // The whole log: its ordinals count from its first entry.
        return Ok(found);
    }
    // Numbered as a read from the page's first entry numbers them.
    for line in &mut found {
        let earlier = extra
            .iter()
            .filter(|b| b.position.time_ns == line.position.time_ns)
            .count();
        let earlier = u32::try_from(earlier).unwrap_or(u32::MAX);
        line.position.ordinal = line.position.ordinal.saturating_sub(earlier);
    }
    let cut = cut_times(&extra, &found);
    let (Some(&from), Some(&to)) = (cut.keys().next(), cut.keys().next_back()) else {
        return Ok(found);
    };
    let mut totals = cut;
    let window = options()
        .since(api_secs(floor_secs(from)))
        .until(api_secs(ceil_secs(to)))
        .build();
    read(daemon, id, window, |line| {
        if let Some(total) = totals.get_mut(&line.position.time_ns) {
            *total += 1;
        }
        ControlFlow::Continue(())
    })
    .await?;
    for (time, total) in totals {
        let held = found
            .iter()
            .filter(|line| line.position.time_ns == time)
            .count();
        // The page is the log's end, so its entries of this time are the
        // last `held` of the `total`. Saturating: an entry of a later
        // second stored before the rest of this time stops the window's
        // read early (`until` is one-sided), and the count comes short;
        // the page then keeps its own numbers.
        let skipped = total.saturating_sub(u32::try_from(held).unwrap_or(u32::MAX));
        for line in found
            .iter_mut()
            .filter(|line| line.position.time_ns == time)
        {
            line.position.ordinal += skipped;
        }
    }
    Ok(found)
}

/// The times of a tail's `page` that entries cut off before it may share,
/// judged from the entries read before it (`before`), each with a count
/// of zero for [`tail`]'s window to fill: every page time one of them has,
/// and, on each stream whose last entry before the page ends no line (or
/// that has none there), the time of the page's first entry on it, which
/// may be a later part of a long line. Empty when the page is clean.
fn cut_times(before: &[LogLine], page: &[LogLine]) -> BTreeMap<i128, u32> {
    let mut times: BTreeMap<i128, u32> = page
        .iter()
        .map(|line| line.position.time_ns)
        .filter(|&time| before.iter().any(|b| b.position.time_ns == time))
        .map(|time| (time, 0))
        .collect();
    for stream in [LogStream::Stdout, LogStream::Stderr, LogStream::Tty] {
        let Some(first) = page.iter().find(|line| line.stream == stream) else {
            continue;
        };
        let line_start = before
            .iter()
            .rev()
            .find(|line| line.stream == stream)
            .is_some_and(|line| line.bytes.last() == Some(&b'\n'));
        if !line_start {
            times.insert(first.position.time_ns, 0);
        }
    }
    times
}

/// The first window for [`older`] just before a page of `lines` (in log
/// order), to find `n` entries: the time the lines span, scaled to `n`
/// of them and by half again, in whole seconds, one at least; `None` for
/// fewer than two lines. Every window costs the daemon a pass over the
/// whole log (`since` reads it from its start, the platform note), so a
/// window that holds the page at once saves the passes a fixed first
/// window doubles through on a slow log, and the lines it reads on a
/// busy one (perf round 5, item 3).
#[must_use]
pub fn window_before(lines: &[LogLine], n: usize) -> Option<Duration> {
    let [first, .., last] = lines else {
        return None;
    };
    let span = (last.position.time_ns - first.position.time_ns).unsigned_abs();
    let count = u128::try_from(lines.len()).unwrap_or(u128::MAX);
    let wanted = u128::try_from(n).unwrap_or(u128::MAX);
    let nanos = span.saturating_mul(wanted).saturating_mul(3) / count.saturating_mul(2);
    let secs = nanos.div_ceil(NANOS.unsigned_abs()).max(1);
    Some(Duration::from_secs(u64::try_from(secs).unwrap_or(u64::MAX)))
}

/// The next window's width after one of `width` seconds found `found` of
/// the `n` entries wanted: twice as wide, or as wide as the entries found
/// say holds `n` and half again, whichever is wider, and never under the
/// usual first window. A first window sized from the page before that
/// falls short (the log was slower before it) so reaches what holds the
/// page in a read or two, not by doubling from a second (perf round 5,
/// item 3: a log slow, then busy, read one window more at the change
/// widening to `usual` and doubling).
fn wider(width: i128, found: usize, n: usize, usual: i128) -> i128 {
    let doubled = width.saturating_mul(2);
    let paced = match (i128::try_from(found), i128::try_from(n)) {
        (Ok(found), Ok(n)) if found > 0 => {
            width.saturating_mul(n.saturating_mul(3)) / found.saturating_mul(2)
        }
        _ => 0,
    };
    doubled.max(paced).max(usual)
}

/// Up to `n` entries before `before`, the last ones before it. Windows of
/// whole seconds end at the second after `before`; the first starts
/// `first` before it ([`window_before`] the page before; 60 s without
/// one), and each next one twice as far (with `first`, as far as the
/// entries found say holds `n` when that is farther, 60 s at least:
/// [`wider`]), until `n` entries are found
/// or the window starts at `created` (the container's creation, when
/// known). Only then is `more` false, unless more than `n` were
/// found.
///
/// # Errors
///
/// The daemon's error (its message kept), or a broken stream.
pub async fn older(
    daemon: &Daemon,
    id: &str,
    before: Position,
    n: usize,
    created: Option<Timestamp>,
    first: Option<Duration>,
) -> anyhow::Result<Page> {
    let until = ceil_secs(before.time_ns);
    let start = created.map_or(1, |created| floor_secs(created.as_nanosecond()).max(1));
    let usual = i128::from(FIRST_WINDOW.as_secs());
    let mut width = first.map_or(usual, |first| i128::from(first.as_secs()).max(1));
    loop {
        let mut since =
            floor_secs(before.time_ns.saturating_sub(width.saturating_mul(NANOS))).max(start);
        if width > i128::from(LAST_WINDOW.as_secs()) {
            since = start;
        }
        // A creation after `before` (a clock moved back): one window.
        let since = since.min(until);
        let mut found = Vec::new();
        let options = options()
            .since(api_secs(since))
            .until(api_secs(until))
            .build();
        read(daemon, id, options, |line| {
            if line.position < before {
                found.push(line);
            }
            ControlFlow::Continue(())
        })
        .await?;
        let whole = since <= start;
        if found.len() >= n || whole {
            // In position order, so the page is cut where the filter cut:
            // an entry stored out of time order (the platform note) lands
            // on its side of `before`.
            found.sort_by_key(|line| line.position);
            let more = !whole || found.len() > n;
            let lines = found.split_off(found.len().saturating_sub(n));
            return Ok(Page { lines, more });
        }
        width = if first.is_some() {
            wider(width, found.len(), n, usual)
        } else {
            width.saturating_mul(2)
        };
    }
}

/// Up to `n` entries after `after`: read from its second, the entries at
/// or before it dropped, stopped at one more than `n` (which sets `more`).
///
/// # Errors
///
/// The daemon's error (its message kept), or a broken stream.
pub async fn newer(daemon: &Daemon, id: &str, after: Position, n: usize) -> anyhow::Result<Page> {
    let mut lines = Vec::new();
    let options = options().since(api_secs(floor_secs(after.time_ns))).build();
    read(daemon, id, options, |line| {
        if line.position > after {
            lines.push(line);
        }
        if lines.len() > n {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .await?;
    let more = lines.len() > n;
    lines.truncate(n);
    Ok(Page { lines, more })
}

/// Which entries [`scan`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// The whole log, from the container's creation.
    All,
    /// The entries before this position.
    Before(Position),
    /// The entries after this position.
    After(Position),
}

/// The log text [`scan`] hands on between yields to the runtime: the log
/// viewer's runtime has one thread, which the screen shares (tui spec,
/// "Whole-log search", Docker). Why not tokio's
/// `task::coop::consume_budget`
/// (<https://docs.rs/tokio/1.54.1/tokio/task/coop/fn.consume_budget.html>):
/// its budget counts operations, and 128 entries of up to 64 KiB each are
/// about 8 MiB between yields; the spec bounds a step by its text.
const YIELD_EVERY: usize = 256 * 1024;

/// Every entry of `range`, oldest first, each to `each` until it breaks:
/// one read of the log, for the log viewer's whole-log search. The
/// Engine API has no search, and its `since` reads from the
/// log's start anyway (the platform note), so the read is one window:
/// from `created` (when known, else the log's start) to the second after
/// `Before`'s position, or from `After`'s second on, filtered here as
/// every read is. Ordinals count from each second's first entry, as the
/// pages' windows do, so a position found here is where a page shows it.
/// The task yields after every 256 KiB of log text, so the screen draws
/// between.
///
/// # Errors
///
/// The daemon's error (its message kept), or a broken stream.
pub async fn scan(
    daemon: &Daemon,
    id: &str,
    range: Range,
    created: Option<Timestamp>,
    mut each: impl FnMut(LogLine) -> ControlFlow<()>,
) -> anyhow::Result<ControlFlow<()>> {
    let start = created.map_or(1, |created| floor_secs(created.as_nanosecond()).max(1));
    let options = match range {
        Range::All => options().since(api_secs(start)).build(),
        Range::Before(before) => options()
            .since(api_secs(start.min(ceil_secs(before.time_ns))))
            .until(api_secs(ceil_secs(before.time_ns)))
            .build(),
        Range::After(after) => options().since(api_secs(floor_secs(after.time_ns))).build(),
    };
    let keep = |position: Position| match range {
        Range::All => true,
        Range::Before(before) => position < before,
        Range::After(after) => position > after,
    };
    let mut stream = outputs(daemon, id, options);
    let mut lines = Lines::default();
    let mut unyielded = 0;
    while let Some(output) = stream.next().await {
        let output = output.with_context(|| format!("reading the log of {id}"))?;
        if lines
            .push_each(output, |line| {
                unyielded += line.bytes.len();
                if keep(line.position) && each(line).is_break() {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })
            .is_break()
        {
            return Ok(ControlFlow::Break(()));
        }
        if unyielded >= YIELD_EVERY {
            unyielded = 0;
            tokio::task::yield_now().await;
        }
    }
    for line in lines.finish() {
        if keep(line.position) && each(line).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// The first `n` entries of the log (the log viewer's Home, tui spec,
/// "Home and End"): one read from the creation (when known, else the
/// log's start), stopped at one more than `n` (which sets `more`), the
/// daemon's stream dropped there, so only the log's start is read. Why
/// not `tail`: it counts from the newest end, and the Engine API has no
/// head option (`LogsOptions` is follow, stdout, stderr, since, until,
/// timestamps and tail).
///
/// # Errors
///
/// The daemon's error (its message kept), or a broken stream.
pub async fn head(
    daemon: &Daemon,
    id: &str,
    n: usize,
    created: Option<Timestamp>,
) -> anyhow::Result<Page> {
    let start = created.map_or(1, |created| floor_secs(created.as_nanosecond()).max(1));
    let mut lines = Vec::new();
    let options = options().since(api_secs(start)).build();
    read(daemon, id, options, |line| {
        lines.push(line);
        if lines.len() > n {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .await?;
    let more = lines.len() > n;
    lines.truncate(n);
    Ok(Page { lines, more })
}

/// The entries after `after` as they come: [`newer`]'s read with
/// `follow`, until the daemon ends the stream (the container stopped) or
/// fails, which is the stream's last item.
pub fn follow(
    daemon: &Daemon,
    id: &str,
    after: Position,
) -> impl Stream<Item = anyhow::Result<LogLine>> + Send + 'static {
    let options = options()
        .since(api_secs(floor_secs(after.time_ns)))
        .follow(true)
        .build();
    let state = Follow {
        outputs: outputs(daemon, id, options),
        lines: Lines::default(),
        queue: VecDeque::new(),
        done: false,
        id: id.to_string(),
        after,
    };
    // futures-util's documented way to turn a state machine into a
    // stream (<https://docs.rs/futures-util/0.3.34/futures_util/stream/fn.unfold.html>).
    futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(line) = state.queue.pop_front() {
                return Some((Ok(line), state));
            }
            if state.done {
                return None;
            }
            match state.outputs.next().await {
                Some(Ok(output)) => {
                    let after = state.after;
                    let queue = &mut state.queue;
                    let _ = state.lines.push_each(output, |line| {
                        if line.position > after {
                            queue.push_back(line);
                        }
                        ControlFlow::Continue(())
                    });
                }
                Some(Err(err)) => {
                    state.done = true;
                    let err = anyhow::Error::new(err)
                        .context(format!("following the log of {}", state.id));
                    return Some((Err(err), state));
                }
                None => {
                    state.done = true;
                    let lines = state.lines.finish();
                    state.keep(lines);
                }
            }
        }
    })
}

/// [`follow`]'s state between items.
struct Follow {
    outputs: BoxStream<'static, Result<LogOutput, bollard::errors::Error>>,
    lines: Lines,
    queue: VecDeque<LogLine>,
    done: bool,
    id: String,
    after: Position,
}

impl Follow {
    fn keep(&mut self, lines: Vec<LogLine>) {
        let after = self.after;
        self.queue
            .extend(lines.into_iter().filter(|line| line.position > after));
    }
}

#[cfg(test)]
mod tests;
