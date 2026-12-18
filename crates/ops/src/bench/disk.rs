//! bench's disk write test (ops spec, "`sb bench`", 2.; decision 12), in
//! process: blocks of zeros written to a temporary file in the working
//! directory, then `File::sync_data` (fdatasync, as bench.sh's `dd
//! conv=fdatasync`), timed from the first write to the end of the sync.

use std::io::{self, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use sb_cli_core::cancel::Shutdown;
use sb_cli_core::theme::Role;
use sb_term_ui::{Cell, Table};

use super::label;

/// The least free space the test runs with (host's disk-space floor, ops
/// decision 12).
pub const MIN_FREE: u64 = 2 * 1024 * 1024 * 1024;

/// How many runs the test makes.
pub const RUNS: usize = 3;

/// The row when the working directory's filesystem has under 2 GiB free.
pub const NO_SPACE: &str = "Not enough space for the disk test";

/// The row when the test file can't be created there.
pub const NO_WRITE: &str = "No write permission in the working directory";

/// The row when the free space can't be read (bench.sh's "Unable to
/// determine available space", in sb's words).
pub const NO_FREE_SPACE: &str = "Unable to determine available space for the disk test";

/// A run's row when it failed (as a failed Speedtest node's).
pub const FAILED: &str = "Test failed";

/// One run's size: `blocks` writes of `block` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub blocks: usize,
    pub block: usize,
}

impl Size {
    /// The bytes one run writes.
    #[must_use]
    pub fn bytes(self) -> usize {
        self.blocks.saturating_mul(self.block)
    }
}

impl Default for Size {
    /// bench.sh's: 2048 blocks of 512 KiB, 1 GiB a run.
    fn default() -> Self {
        Self {
            blocks: 2048,
            block: 512 * 1024,
        }
    }
}

/// Why a run didn't measure.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// The test file couldn't be created in the directory.
    #[error("creating the test file: {0}")]
    Create(io::Error),
    /// A write or the sync failed.
    #[error("writing the test file: {0}")]
    Write(io::Error),
    /// Stopped between blocks.
    #[error("interrupted")]
    Interrupted,
}

/// One run in `dir`: `size`'s blocks of zeros written to a new temporary
/// file, then synced, and the file removed. `keep_going` is asked before
/// each block; when it says no the run stops there. The file is removed
/// on every path: tempfile's `NamedTempFile` deletes it when dropped, and
/// while the run lasts a hook removes it before a second Ctrl-C's exit.
/// The file is created `0600` and exclusively (`O_EXCL`), tempfile's
/// defaults
/// (<https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.tempfile_in>,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.permissions>).
/// Blocking: run it on the blocking pool (cli-core's `spawn::blocking`).
///
/// # Errors
///
/// [`RunError`]: the file can't be created, a write or the sync fails,
/// or `keep_going` stopped it.
pub fn run(
    dir: &Path,
    size: Size,
    shutdown: &Shutdown,
    keep_going: impl Fn() -> bool,
) -> Result<Duration, RunError> {
    let file = tempfile::Builder::new()
        .prefix(".sb-bench-")
        .tempfile_in(dir)
        .map_err(RunError::Create)?;
    let path = file.path().to_path_buf();
    // Tiny, as cli-core asks of a forced-exit hook: one unlink.
    let _remove = shutdown.on_forced_exit(move || {
        let _ = std::fs::remove_file(&path);
    });
    let zeros = vec![0u8; size.block];
    let started = Instant::now();
    for _ in 0..size.blocks {
        if !keep_going() {
            return Err(RunError::Interrupted);
        }
        file.as_file().write_all(&zeros).map_err(RunError::Write)?;
    }
    file.as_file().sync_data().map_err(RunError::Write)?;
    let elapsed = started.elapsed();
    // The run measured; a failed unlink is logged, not a failed run.
    if let Err(err) = file.close() {
        tracing::warn!(error = %err, "disk test file not removed");
    }
    Ok(elapsed)
}

/// MB/s (10^6 bytes, as dd reports) for `bytes` written in `elapsed`.
#[must_use]
pub fn rate(bytes: usize, elapsed: Duration) -> f64 {
    // `u32` converts to `f64` exactly; a run is far under 4 GiB.
    let bytes = f64::from(u32::try_from(bytes).unwrap_or(u32::MAX));
    bytes / elapsed.as_secs_f64().max(f64::MIN_POSITIVE) / 1e6
}

/// How the test went.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It didn't run: the row's text.
    Skipped(&'static str),
    /// Each run's MB/s, none for a failed run.
    Runs(Vec<Option<f64>>),
}

/// The Disk write section's rows (bench's ruled layout): `1st run` to
/// `3rd run` and `Average` (of the runs that measured), one decimal,
/// right-aligned in a column 14 wide (`RATE`), a failed run's `Test
/// failed` in Problem; or the one `Skipped` row saying why it didn't run,
/// in Warn. `Average`'s label and value are bold, its label Muted as
/// every label.
#[must_use]
pub fn table(outcome: &Outcome) -> Table {
    match outcome {
        Outcome::Skipped(why) => {
            let mut table = super::rows();
            table.row([label("Skipped"), Cell::new(*why).role(Role::Warn)]);
            table
        }
        Outcome::Runs(runs) => {
            let mut table = runs_table();
            for (text, rate) in RUNS_LABELS.iter().zip(runs) {
                table.row([label(text), shown(*rate)]);
            }
            let measured: Vec<f64> = runs.iter().flatten().copied().collect();
            let average = (!measured.is_empty()).then(|| {
                measured.iter().sum::<f64>()
                    / f64::from(u32::try_from(measured.len()).unwrap_or(u32::MAX))
            });
            table.row([label("Average").bold(), shown(average).bold()]);
            table
        }
    }
}

/// The runs' labels, in order.
const RUNS_LABELS: [&str; RUNS] = ["1st run", "2nd run", "3rd run"];

/// The runs' table, its rates right-aligned in a column 14 wide.
fn runs_table() -> Table {
    super::rows().right_align(1).min_width(1, super::RATE)
}

/// A rate, one decimal, or a failed run's `Test failed` in Problem.
fn shown(rate: Option<f64>) -> Cell {
    rate.map_or_else(
        || Cell::new(FAILED).role(Role::Problem),
        |r| Cell::new(format!("{r:.1} MB/s")),
    )
}

/// The section while it runs (ops spec, "`sb bench`", Progress): the
/// runs measured so far as [`table`] shows them, `running` in the next
/// run's cell, the later runs and `Average` with empty values.
#[must_use]
pub fn live_table(runs: &[Option<f64>], running: Cell) -> Table {
    let mut table = runs_table();
    let mut running = Some(running);
    for (n, text) in RUNS_LABELS.iter().enumerate() {
        let cell = match runs.get(n) {
            Some(rate) => shown(*rate),
            None => running.take().unwrap_or_else(|| Cell::new("")),
        };
        table.row([label(text), cell]);
    }
    table.row([label("Average").bold(), Cell::new("")]);
    table
}

#[cfg(test)]
mod tests;
