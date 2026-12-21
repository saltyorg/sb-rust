//! bench's Speedtest section (ops spec, "`sb bench`", 3.; decision 13):
//! Ookla's CLI pinned per architecture, downloaded through release's
//! verified download, its one `speedtest` entry extracted, checked as an
//! ELF for this machine, then run against bench.sh's nodes
//! (`cmd/bench_script.sh`, `speed` and `speed_test`), each node's result
//! shown as the script shows it. docs/platform-notes/speedtest.md records
//! the CLI's JSON and `HOME` as one run showed them.

use std::fs::OpenOptions;
use std::io::{self, Seek as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sb_cli_core::cancel::{CancellationToken, RestoreHook, Shutdown};
use sb_cli_core::fork_lock::CopyError;
use sb_cli_core::theme::Role;
use sb_exec::{Cmd, Ending};
use sb_release::Arch;
use sb_term_ui::{Cell, Heading, Table};

use super::label;

/// A pinned archive: its URL, size and SHA-256 (hex).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pin {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Ookla's 1.3.0 `linux-x86_64` archive (sb-go pins 1.2.0,
/// host/benchmark.go:20-22), its size and digest taken from Ookla's
/// download (docs/platform-notes/speedtest.md).
const X86_64_URL: &str =
    "https://install.speedtest.net/app/cli/ookla-speedtest-1.3.0-linux-x86_64.tgz";
const X86_64_SIZE: u64 = 1_013_225;
const X86_64_SHA256: &str = "e0ab79b62393c1d8950ac35cbf49385544b7bc515b6d2c354475dbccca055a7d";

/// Ookla's 1.3.0 `linux-aarch64` archive, as above.
const AARCH64_URL: &str =
    "https://install.speedtest.net/app/cli/ookla-speedtest-1.3.0-linux-aarch64.tgz";
const AARCH64_SIZE: u64 = 1_031_946;
const AARCH64_SHA256: &str = "ef97c6f3c3717744e71ea986452599251c2f66105b84186fe7a364ebcb2279a6";

/// The largest archive and `speedtest` entry accepted (sb-go's 64 MiB).
pub const MAX_SIZE: u64 = 64 << 20;

/// Each node's limit (ops spec: 120 s).
pub const NODE_TIMEOUT: Duration = Duration::from_secs(120);

impl Pin {
    /// The pin for `arch`.
    #[must_use]
    pub fn for_arch(arch: Arch) -> Pin {
        let (url, size, sha256) = match arch {
            Arch::Amd64 => (X86_64_URL, X86_64_SIZE, X86_64_SHA256),
            Arch::Arm64 => (AARCH64_URL, AARCH64_SIZE, AARCH64_SHA256),
        };
        Pin {
            url: url.to_owned(),
            size,
            sha256: sha256.to_owned(),
        }
    }

    /// The pin as release's [`sb_release::Asset`].
    ///
    /// # Errors
    ///
    /// The URL or the digest isn't valid, or release refuses the asset.
    pub fn asset(&self) -> anyhow::Result<sb_release::Asset> {
        let url = reqwest::Url::parse(&self.url)?;
        let mut sha256 = [0u8; 32];
        hex::decode_to_slice(&self.sha256, &mut sha256)?;
        Ok(sb_release::Asset::pinned(url, self.size, sha256)?)
    }
}

/// A node bench tests against: its name and Ookla server id (none for
/// Speedtest.net's choice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub name: &'static str,
    pub id: Option<&'static str>,
}

/// bench.sh's nodes, in its order (`speed`, bench_script.sh:115-128),
/// less the ones Ookla retired (ops decision 48, 2026-11-23): Suzhou
/// (5396) and Ningbo (59387) dropped, no mainland-China server being
/// left in Ookla's list for them, Los Angeles moved off 7190, and
/// Montreal off 64420 (2026-12-21); with Johannesburg added (ops decision
/// 50, 2026-11-24).
pub const NODES: [Node; 11] = [
    Node {
        name: "Speedtest.net",
        id: None,
    },
    // Frontier's Los Angeles server (sponsor `Frontier`), chosen
    // 2026-11-23: in Ookla's server list, a real test through it with
    // the CLI 1.2.0 completed, a carrier's own host. bench.sh's 7190
    // answered `NoServersException` then.
    Node {
        name: "Los Angeles, US",
        id: Some("14236"),
    },
    Node {
        name: "Dallas, US",
        id: Some("22288"),
    },
    // Beanfield's Montreal server (sponsor `Beanfield`), chosen
    // 2026-12-21: in Ookla's server list, a carrier's own host. UNVERIFIED:
    // no real test through it has completed yet. bench.sh's 64420 answers
    // `NoServersException`.
    Node {
        name: "Montreal, CA",
        id: Some("16045"),
    },
    Node {
        name: "Paris, FR",
        id: Some("61933"),
    },
    Node {
        name: "Amsterdam, NL",
        id: Some("41423"),
    },
    // Openserve's Johannesburg server (sponsor `Openserve`, Telkom's
    // wholesale network), chosen 2026-11-24: in Ookla's server list, a
    // real test through it with the CLI 1.2.0 completed, a carrier's own
    // host. Not one of bench.sh's nodes.
    Node {
        name: "Johannesburg, ZA",
        id: Some("48611"),
    },
    Node {
        name: "Hong Kong, CN",
        id: Some("32155"),
    },
    Node {
        name: "Singapore, SG",
        id: Some("13623"),
    },
    Node {
        name: "Taipei, CN",
        id: Some("65092"),
    },
    Node {
        name: "Tokyo, JP",
        id: Some("48463"),
    },
];

/// Why the archive's `speedtest` couldn't be taken.
#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("read archive: {0}")]
    Read(io::Error),
    #[error("archive contains duplicate speedtest entries")]
    Duplicate,
    #[error("speedtest archive entry is not a regular file")]
    NotRegular,
    #[error("speedtest archive entry has invalid size {0}")]
    Size(u64),
    #[error("write Speedtest executable: {0}")]
    Write(io::Error),
    #[error("archive does not contain speedtest")]
    Missing,
}

/// The one regular entry named `speedtest` in the gzipped tar `archive`,
/// written to `destination` (created exclusively, 0700), as
/// sb-go's `extractSpeedtest`: a second such entry, one that isn't a
/// regular file, or a size of 0 or over 64 MiB fails, and a file it
/// created is removed then. tar's reader over flate2's `MultiGzDecoder`,
/// as Go's multistream `gzip.Reader`
/// (<https://docs.rs/tar/0.4.46/tar/struct.Archive.html#method.entries>,
/// <https://docs.rs/flate2/1.1.10/flate2/read/struct.MultiGzDecoder.html>).
/// Why not tar's `Entry::unpack`: it takes the archive's mode and
/// times, overwrites a file already there, and has no size cap or sb-go's
/// texts (as python-env's uv extraction notes). Blocking: run it on the
/// blocking pool.
///
/// # Errors
///
/// [`ExtractError`] saying which.
pub fn extract(archive: &Path, destination: &Path) -> Result<(), ExtractError> {
    let file = std::fs::File::open(archive).map_err(ExtractError::Read)?;
    let mut tar = tar::Archive::new(flate2::read::MultiGzDecoder::new(file));
    let mut found = false;
    for entry in tar.entries().map_err(ExtractError::Read)? {
        let mut entry = entry.map_err(ExtractError::Read)?;
        if entry.path().map_err(ExtractError::Read)?.as_os_str() != "speedtest" {
            continue;
        }
        if found {
            let _ = std::fs::remove_file(destination);
            return Err(ExtractError::Duplicate);
        }
        if !entry.header().entry_type().is_file() {
            return Err(ExtractError::NotRegular);
        }
        let size = entry.size();
        if size == 0 || size > MAX_SIZE {
            return Err(ExtractError::Size(size));
        }
        write_entry(&mut entry, size, destination).map_err(ExtractError::Write)?;
        found = true;
    }
    if found {
        Ok(())
    } else {
        Err(ExtractError::Missing)
    }
}

/// `entry` (tar already limits it to its `size`) into a new 0700 file at
/// `destination`; the file is removed again when anything after its
/// creation fails, and one already there is left alone. Not synced: it
/// lives in bench's private directory, removed with the run.
///
/// The entry is decompressed first into a scratch file beside
/// `destination`, outside cli-core's fork lock: sb never runs that file,
/// so a child that inherits its handle does no harm (tempfile's
/// `NamedTempFile`, removed when dropped,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html>).
/// Then `destination` is opened, filled by a local copy and closed under
/// the lock (cli-core's `copy_to_program`, as sb-release copies a download),
/// so no child sb starts meanwhile holds it open when the nodes run it
/// (ETXTBSY, `fork_lock`): the lock is held for a local copy, not for the
/// decompression's work. Why not the bytes in memory: a write from memory
/// still holds the lock for the whole write, and holds the program in
/// memory.
fn write_entry(entry: &mut impl io::Read, size: u64, destination: &Path) -> io::Result<()> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let mut scratch = tempfile::Builder::new()
        .prefix(".speedtest-")
        .tempfile_in(parent)?;
    let unpacked = io::copy(entry, scratch.as_file_mut())?;
    if unpacked != size {
        return Err(io::Error::other(format!(
            "entry size mismatch: expected {size} bytes, got {unpacked}"
        )));
    }
    scratch.as_file_mut().rewind()?;
    // A failed create leaves a file already there alone; a failed copy
    // removes the file made here.
    let copied = match sb_cli_core::fork_lock::copy_to_program(scratch.as_file_mut(), || {
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(destination)?;
        Ok((output, ()))
    }) {
        Ok(((), copied)) => Ok(copied),
        Err(CopyError::Open(err)) => return Err(err),
        Err(CopyError::Copy(err)) => Err(err),
    };
    drop(scratch);
    let written = copied.and_then(|written| {
        if written == size {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "entry size mismatch: expected {size} bytes, got {written}"
            )))
        }
    });
    if written.is_err() {
        let _ = std::fs::remove_file(destination);
    }
    written
}

/// One node's row, as bench.sh shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum Measured {
    /// Upload and download in Mbps and the latency in ms, each with two
    /// decimals and its unit, as the CLI's text prints them.
    Speeds {
        upload: String,
        download: String,
        latency: String,
    },
    /// The CLI failed (bench.sh's `Test failed`).
    Failed,
    /// The node's server isn't in Ookla's list any more (`Server gone`,
    /// ops decision 48). Its text is as wide as `Test failed`, which the
    /// report's layout is sized by before the nodes run
    /// (`later_tables`).
    Gone,
    /// Ookla refused the test, as this address asked for too many
    /// (`Rate limit`, ops decision 55): nothing is wrong with the network.
    Limited,
    /// It answered without the three values (`Failed to parse results`).
    Unparsed,
}

/// The three values a node's JSON gives; serde skips every other field
/// (the interface, server and result ones are never read).
#[derive(serde::Deserialize)]
struct NodeJson {
    ping: Ping,
    download: Bandwidth,
    upload: Bandwidth,
}

#[derive(serde::Deserialize)]
struct Ping {
    latency: f64,
}

#[derive(serde::Deserialize)]
struct Bandwidth {
    bandwidth: f64,
}

/// The CLI's JSON log line (`{"type":"log",...,"message":...,
/// "level":...}`, docs/platform-notes/speedtest.md); serde skips its
/// `timestamp`.
#[derive(serde::Deserialize)]
struct LogLine {
    #[serde(rename = "type")]
    kind: String,
    level: String,
    message: String,
}

/// Whether the CLI's `stderr` has its error log line for a server id
/// that isn't in Ookla's list (`Configuration - No servers defined
/// (NoServersException)`, docs/platform-notes/speedtest.md): the
/// parsed line's `type`, `level` and `message`, not the raw text.
fn server_gone(stderr: &str) -> bool {
    stderr
        .lines()
        .filter_map(|line| serde_json::from_str::<LogLine>(line).ok())
        .any(|log| {
            log.kind == "log" && log.level == "error" && log.message.contains("NoServersException")
        })
}

/// Whether the CLI's `stderr` has its line for Ookla's limit on an
/// address's requests, `[<time>] [error] Limit reached:`
/// (docs/platform-notes/speedtest.md). Read as text: the CLI writes this
/// one as plain text with `--format=json` too. Not by its exit code, 173,
/// which its documentation doesn't give, nor by the text below the line,
/// which is the server's.
fn limited(stderr: &str) -> bool {
    stderr
        .lines()
        .any(|line| line.trim_end().ends_with(" [error] Limit reached:"))
}

/// A node's row from the CLI's JSON (`--format=json`): `upload.bandwidth`
/// and `download.bandwidth` in bytes per second, shown in Mbps (10^6
/// bits) as the CLI's text does, and `ping.latency` in ms, its text's
/// `Idle Latency` (docs/platform-notes/speedtest.md).
#[must_use]
pub fn parse(stdout: &str) -> Measured {
    match serde_json::from_str::<NodeJson>(stdout) {
        Ok(result) => Measured::Speeds {
            upload: format!("{:.2} Mbps", result.upload.bandwidth * 8.0 / 1e6),
            download: format!("{:.2} Mbps", result.download.bandwidth * 8.0 / 1e6),
            latency: format!("{:.2} ms", result.ping.latency),
        },
        Err(_) => Measured::Unparsed,
    }
}

/// `speedtest` (`program`) against `node`, as bench.sh runs it, with
/// `--format=json` (the CLI's own machine-readable output), `HOME` set to
/// `home` (and `XDG_CONFIG_HOME` removed) so its licence file stays there, within `timeout`, stopped by
/// `token`. Only an exit of 0 with the three values measures; a failed
/// run of a node with a server id whose stderr says the server is gone
/// is [`Measured::Gone`], and one Ookla refused for too many requests
/// [`Measured::Limited`]. Its
/// stdout and stderr reach neither the screen nor the log.
///
/// # Errors
///
/// `interrupted` when `token` was cancelled while it ran.
pub async fn run_node(
    program: &Path,
    home: &Path,
    node: Node,
    timeout: Duration,
    token: &CancellationToken,
) -> anyhow::Result<Measured> {
    let mut cmd = Cmd::new(program.as_os_str())
        .arg("--format=json")
        .arg("--progress=no")
        .arg("--accept-license")
        .arg("--accept-gdpr");
    if let Some(id) = node.id {
        cmd = cmd.shown_value(format!("--server-id={id}"));
    }
    // The licence file goes under `$HOME`, which mustn't be root's.
    // `XDG_CONFIG_HOME`, which the CLI doesn't read today, is removed so a
    // later one that does stays in `home` too.
    let ran = cmd
        .env("HOME", home.to_string_lossy())
        .env_remove("XDG_CONFIG_HOME")
        .timeout(timeout)
        .capture(token)
        .await;
    let ran = match ran {
        Ok(ran) => ran,
        Err(err) => {
            tracing::warn!(node = node.name, error = %err, cause = %err.cause(), "speedtest didn't start");
            return Ok(Measured::Failed);
        }
    };
    match ran.outcome.ending {
        Ending::Interrupted => anyhow::bail!("interrupted"),
        Ending::Exited(0) => {
            let measured = parse(&ran.stdout);
            if measured == Measured::Unparsed {
                tracing::warn!(node = node.name, "speedtest's answer had no results");
            }
            Ok(measured)
        }
        // Only a node with a server id: for Speedtest.net's own choice the
        // line says no server was found at all.
        ending if node.id.is_some() && server_gone(&ran.stderr) => {
            tracing::warn!(node = node.name, id = node.id, %ending, "speedtest's server is gone");
            Ok(Measured::Gone)
        }
        ending if limited(&ran.stderr) => {
            tracing::warn!(node = node.name, %ending, "Ookla limits this address's speedtests");
            Ok(Measured::Limited)
        }
        ending => {
            tracing::warn!(node = node.name, %ending, "speedtest failed");
            Ok(Measured::Failed)
        }
    }
}

/// The section's outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It couldn't be prepared: why.
    Unavailable(String),
    /// Each node run, in order.
    Nodes(Vec<(Node, Measured)>),
}

/// The Speedtest section's heading: its name, and the node count, muted,
/// when the nodes ran (`sb list`'s `  31 tags`).
#[must_use]
pub fn heading(outcome: &Outcome) -> Heading {
    let heading = super::heading("Speedtest");
    match outcome {
        Outcome::Unavailable(_) => heading,
        Outcome::Nodes(nodes) => heading.hint(format!("  {} nodes", nodes.len()), Role::Muted),
    }
}

/// The Speedtest section's rows (bench's ruled layout): `Node`, `Upload`,
/// `Download` and `Latency` under muted headings, the figures
/// right-aligned in columns 14, 14 and 11 wide, a failed node's text
/// right-aligned in the Upload column in Problem (a gone server's and
/// Ookla's limit's in Warn); or the one `Skipped` row saying why it
/// didn't run, in Warn.
#[must_use]
pub fn table(outcome: &Outcome) -> Table {
    match outcome {
        Outcome::Unavailable(cause) => {
            let mut table = super::rows();
            table.row([
                label("Skipped"),
                Cell::new(format!("Speedtest unavailable: {cause}")).role(Role::Warn),
            ]);
            table
        }
        Outcome::Nodes(nodes) => {
            let mut table = nodes_table();
            for (node, measured) in nodes {
                table.row(node_row(node, measured));
            }
            table
        }
    }
}

/// The nodes' table: `Node`, `Upload`, `Download` and `Latency` under
/// muted headings, the figures right-aligned in columns 14, 14 and 11
/// wide.
fn nodes_table() -> Table {
    Table::ruled(["Node", "Upload", "Download", "Latency"])
        .min_width(0, super::LABEL)
        .right_align(1)
        .min_width(1, super::RATE)
        .right_align(2)
        .min_width(2, super::RATE)
        .right_align(3)
        .min_width(3, LATENCY)
}

/// A node's row: its name and figures, or its failure in the Upload
/// column, in Problem (a gone server and Ookla's limit in Warn).
fn node_row(node: &Node, measured: &Measured) -> Vec<Cell> {
    let failed = |text: &str, role| vec![Cell::new(node.name), Cell::new(text).role(role)];
    match measured {
        Measured::Speeds {
            upload,
            download,
            latency,
        } => [node.name, upload, download, latency]
            .map(Cell::new)
            .to_vec(),
        Measured::Failed => failed("Test failed", Role::Problem),
        Measured::Gone => failed("Server gone", Role::Warn),
        Measured::Limited => failed("Rate limit", Role::Warn),
        Measured::Unparsed => failed("Failed to parse results", Role::Problem),
    }
}

/// The section's heading while its nodes run: the node count they will
/// have when they all ran.
#[must_use]
pub fn live_heading() -> Heading {
    super::heading("Speedtest").hint(format!("  {} nodes", NODES.len()), Role::Muted)
}

/// The section while the Speedtest is downloaded (ops spec, "`sb
/// bench`", Progress): one `Preparing` row, `preparing` its value.
#[must_use]
pub fn preparing_table(preparing: Cell) -> Table {
    let mut table = super::rows();
    table.row([label("Preparing"), preparing]);
    table
}

/// The section while its nodes run: the nodes measured so far (`done`,
/// in [`NODES`]' order) as [`table`] shows them, `testing` in the next
/// node's Upload cell, the nodes after it listed by name, muted.
#[must_use]
pub fn live_table(done: &[Measured], testing: Cell) -> Table {
    let mut table = nodes_table();
    let mut testing = Some(testing);
    for (n, node) in NODES.iter().enumerate() {
        match done.get(n) {
            Some(measured) => table.row(node_row(node, measured)),
            None => match testing.take() {
                Some(cell) => table.row([Cell::new(node.name), cell]),
                None => table.row([Cell::new(node.name).role(Role::Muted)]),
            },
        }
    }
    table
}

/// The Latency column's width, its gap included: `270.00 ms` and two
/// spaces.
const LATENCY: usize = 11;

/// A prepared Speedtest: the private directory holding the program (and
/// the CLI's `HOME`), removed when dropped, or by a forced exit's hook
/// (a second signal skips the drop) while it lives.
#[derive(Debug)]
pub struct Prepared {
    dir: tempfile::TempDir,
    program: PathBuf,
    /// Dropped after `dir`: the hook stays until the directory is gone.
    _removed: Option<RestoreHook>,
}

impl Prepared {
    /// A prepared Speedtest of `program` in `dir` (tests: a stand-in that
    /// isn't an ELF).
    #[cfg(test)]
    pub(crate) fn of(dir: tempfile::TempDir, program: PathBuf) -> Self {
        Self {
            dir,
            program,
            _removed: None,
        }
    }

    /// The program's path.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The directory the CLI's `HOME` points at.
    #[must_use]
    pub fn home(&self) -> &Path {
        self.dir.path()
    }
}

/// Download `pin` through `releases` into a new private directory in
/// `parent` (0700, tempfile's `TempDir` with `Builder::permissions`:
/// tempfile's own default is the umask's; `parent` is `/tmp`, sticky,
/// not `$TMPDIR`), take its `speedtest` out and check it is an ELF for
/// `arch`; the archive is removed once read
/// (<https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.permissions>).
///
/// # Errors
///
/// The cause, in sb-go's words where it has them (`prepare Speedtest:
/// ...` is the caller's): the pin, the download or its digest, the
/// archive, the ELF check, or `interrupted`.
pub async fn prepare(
    releases: &sb_release::Releases,
    pin: &Pin,
    arch: Arch,
    parent: &Path,
    shutdown: &Shutdown,
    step: &mut sb_term_ui::Step,
) -> anyhow::Result<Prepared> {
    use std::os::unix::fs::PermissionsExt as _;
    let asset = pin.asset()?;
    let dir = tempfile::Builder::new()
        .prefix("sb-bench-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let removed = shutdown.on_forced_exit(remove_on_forced_exit(dir.path().to_path_buf()));
    let staged = releases
        .download(
            &asset,
            sb_release::Stage {
                dir: dir.path(),
                prefix: "speedtest-",
                max_size: MAX_SIZE,
            },
            step,
        )
        .await?;
    let program = dir.path().join("speedtest");
    let (archive, target) = (staged.path().to_path_buf(), program.clone());
    sb_cli_core::spawn::blocking(move || {
        extract(&archive, &target)?;
        sb_release::check_elf(&target, arch)?;
        anyhow::Ok(())
    })
    .await??;
    drop(staged);
    Ok(Prepared {
        dir,
        program,
        _removed: Some(removed),
    })
}

/// The forced-exit hook for the private directory `dir`: a second signal
/// ends sb without `TempDir`'s drop, which would leave the program and
/// its `HOME` in `/tmp`. Small, as cli-core asks of a hook: the directory
/// holds the program, the CLI's few files and, while it downloads, the
/// archive. std's `remove_dir_all` doesn't follow symbolic links
/// (<https://doc.rust-lang.org/std/fs/fn.remove_dir_all.html>), and the
/// directory is sb's own (0700).
pub(crate) fn remove_on_forced_exit(dir: PathBuf) -> impl Fn() + Send + 'static {
    move || {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests;
