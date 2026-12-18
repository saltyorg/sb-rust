//! The host's uv and uvx (python-env spec, step 2; sb-go's `python/uv.go`,
//! `ensureVersionWithProxyAndRuntime`, `binaryVersionWithRuntime` and
//! `extractUVBinary`): both probed, and when either isn't the uv this sb
//! pins, that release installed from astral-sh's GitHub release through
//! sb-release (R1-R6: the metadata, the verified download, the
//! activation), its two binaries read out of the archive with tar and
//! flate2 (decision 13), each checked with `--version` before it replaces
//! the host's.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::time::Duration;

use sb_cli_core::fork_lock::CopyError;
use sb_release::{Arch, GithubRepo, Query, Stage};
use sb_term_ui::Step;
use tokio_util::sync::CancellationToken;

use crate::Env;
use crate::isolate::{self, IsolateError, Kind};

/// uv's releases (decision 4: uv stays a host CLI, from astral-sh).
pub const UV_REPO: GithubRepo = GithubRepo {
    owner: "astral-sh",
    name: "uv",
};

/// Each `--version` probe's limit (spec, difference 8).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// The archive's download cap, and each binary's in it (sb-go's 128 MiB
/// both).
const MAX_ARCHIVE: u64 = 128 << 20;
const MAX_BINARY: u64 = 128 << 20;

/// The two binaries, uv first, in the order sb-go extracts and activates
/// them.
const NAMES: [&str; 2] = ["uv", "uvx"];

/// Why uv or uvx couldn't be probed or installed, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum UvError {
    /// The probe's child couldn't be prepared.
    #[error(transparent)]
    Isolate(#[from] IsolateError),
    /// The probe couldn't run or failed (exec's text).
    #[error("{0}")]
    Run(String),
    /// Its output isn't `<name> <version> ...` (sb-go's text).
    #[error("unexpected {name} version output {output:?}")]
    Output { name: &'static str, output: String },
    /// A binary that failed its probe can't even be looked at.
    #[error("error checking installed {name}: {cause}")]
    Check {
        name: &'static str,
        cause: io::Error,
    },
    /// The release's metadata, or its asset, wasn't usable.
    #[error("error fetching uv {version} release metadata: {cause}")]
    Metadata {
        version: String,
        cause: sb_release::Error,
    },
    /// The archive's download failed or didn't verify.
    #[error("error downloading uv: {0}")]
    Download(sb_release::Error),
    /// The layout puts uv and uvx in different directories.
    #[error("uv and uvx destinations must share a directory")]
    Destinations,
    /// A file or directory of the install couldn't be made.
    #[error("{what}: {cause}")]
    Io { what: String, cause: io::Error },
    /// A binary couldn't be read out of the archive.
    #[error("error extracting {name} binary: {cause}")]
    Extract {
        name: &'static str,
        cause: ExtractError,
    },
    /// A staged binary's own probe failed.
    #[error("error verifying staged {name}: {cause}")]
    Verify {
        name: &'static str,
        cause: Box<UvError>,
    },
    /// A staged binary is another release than the one asked for.
    #[error("downloaded {name} reports version {found}, expected {expected}")]
    Staged {
        name: &'static str,
        found: String,
        expected: String,
    },
    /// Ctrl-C during the probes: nothing was asked of GitHub.
    #[error("interrupted")]
    Interrupted,
    /// A verified binary couldn't replace the host's.
    #[error("error activating {name} {version}: {cause}")]
    Activate {
        name: &'static str,
        version: String,
        cause: sb_release::Error,
    },
}

/// Why one binary couldn't be read out of the archive (sb-go's
/// `extractUVBinary` texts).
#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("error opening tarball: {0}")]
    Open(io::Error),
    #[error("error creating gzip reader: {0}")]
    Gzip(io::Error),
    #[error("error reading tar: {0}")]
    Read(io::Error),
    /// The first entry of that name is a link, a directory or another
    /// kind.
    #[error("{name} archive entry is not a regular file")]
    NotRegular { name: &'static str },
    #[error("{name} archive entry has invalid size {size}")]
    Size { name: &'static str, size: u64 },
    #[error(
        "error creating a scratch file for the {name} binary in {}: {cause}",
        dir.display()
    )]
    Scratch {
        name: &'static str,
        dir: std::path::PathBuf,
        cause: io::Error,
    },
    #[error("error opening staged {name} binary: {cause}")]
    Create {
        name: &'static str,
        cause: io::Error,
    },
    // sb-go says "uv binary" for uvx too.
    #[error("error writing uv binary: {0}")]
    Write(io::Error),
    #[error("error syncing uv binary: {0}")]
    Sync(io::Error),
    #[error("{name} archive entry size mismatch: expected {expected} bytes, got {written}")]
    Mismatch {
        name: &'static str,
        expected: u64,
        written: u64,
    },
    #[error("{name} binary not found in tarball")]
    NotFound { name: &'static str },
}

/// The version in `output`, which must start with `name` (sb-go splits
/// the trimmed output at white space: `uv 0.13.4 (abc 2026-01-01)`).
fn parse_version(name: &'static str, output: &str) -> Result<String, UvError> {
    let output = output.trim();
    let mut fields = output.split_whitespace();
    match (fields.next(), fields.next()) {
        (Some(first), Some(version)) if first == name => Ok(version.to_string()),
        _ => Err(UvError::Output {
            name,
            output: output.to_string(),
        }),
    }
}

/// The version `program` reports as `name`: `<program> --no-config
/// --version`, isolated as every uv child, captured within 10 s.
///
/// # Errors
///
/// [`UvError`]: the child can't be prepared or run, fails, or prints
/// something else.
pub async fn version_of(
    env: &Env<'_>,
    program: &Path,
    name: &'static str,
    token: &CancellationToken,
) -> Result<String, UvError> {
    let probe = env
        .isolated(Kind::Uv { cache: false }, program)?
        .map(|cmd| cmd.arg("--version").timeout(PROBE_TIMEOUT));
    let output = crate::captured(&probe.cmd, token)
        .await
        .map_err(UvError::Run)?;
    parse_version(name, &output)
}

/// Whether the layout's uv and uvx both report `env.uv_version` (spec,
/// step 2, its first bullet). A binary that fails its probe is replaced,
/// unless it can't even be looked at (sb-go stops there).
///
/// # Errors
///
/// [`UvError::Check`] when a binary that failed its probe can't be
/// `stat`ed for a reason other than its absence.
pub async fn is_installed(env: &Env<'_>, token: &CancellationToken) -> Result<bool, UvError> {
    let (first, second) = tokio::join!(
        version_of(env, &env.layout.uv, NAMES[0], token),
        version_of(env, &env.layout.uvx, NAMES[1], token),
    );
    let mut installed = true;
    for ((path, name), res) in [
        ((&env.layout.uv, NAMES[0]), first),
        ((&env.layout.uvx, NAMES[1]), second),
    ] {
        match res {
            Ok(found) if found == env.uv_version => {}
            Ok(found) => {
                tracing::info!(name, %found, "replacing another release");
                installed = false;
            }
            Err(err) => {
                if let Err(cause) = std::fs::metadata(path)
                    && cause.kind() != io::ErrorKind::NotFound
                {
                    return Err(UvError::Check { name, cause });
                }
                tracing::info!(name, cause = %err, "replacing an unusable or missing binary");
                installed = false;
            }
        }
    }
    Ok(installed)
}

/// "Ensuring uv <v> is installed" (spec, step 2): nothing when both
/// binaries are the pinned release; otherwise that release from
/// astral-sh, installed over them.
///
/// # Errors
///
/// [`UvError`]: the first part that fails, with sb-go's text (a Ctrl-C
/// shows in the metadata's or download's); the host's binaries are as
/// they were unless an activation itself failed.
pub async fn ensure_installed(step: &mut Step, env: &Env<'_>) -> Result<(), UvError> {
    let token = step.token();
    if is_installed(env, &token).await? {
        return Ok(());
    }
    // A Ctrl-C during the probes fails them; it isn't a reason to install.
    if token.is_cancelled() {
        return Err(UvError::Interrupted);
    }
    install(step, env, &token).await
}

/// uv's archive for `arch` (decision 8; sb-go hard-codes `x86_64`).
#[must_use]
pub fn asset_name(arch: Arch) -> String {
    format!("uv-{}-unknown-linux-gnu.tar.gz", arch.rust_name())
}

/// The pinned release installed (sb-go's `ensureVersionWithProxyAndRuntime`
/// after its probes): its metadata by tag, the archive downloaded and
/// verified into a scratch directory, uv and uvx extracted to fixed names
/// in a `.uv-install-*` directory beside the targets, each staged binary's
/// `--version` checked, then each moved beside its target and activated,
/// uv first.
async fn install(step: &mut Step, env: &Env<'_>, token: &CancellationToken) -> Result<(), UvError> {
    let version = env.uv_version;
    let targets = [&env.layout.uv, &env.layout.uvx];
    let dir = match targets.map(|target| target.parent()) {
        [Some(uv), Some(uvx)] if uv == uvx => uv,
        _ => return Err(UvError::Destinations),
    };
    let asset = asset_name(env.arch);
    let release = env
        .release
        .release(UV_REPO, Query::Tag(version.to_owned()), &asset, step)
        .await
        .map_err(|cause| UvError::Metadata {
            version: version.to_owned(),
            cause,
        })?;
    tracing::info!(url = %release.asset.url(), "downloading uv");
    let scratch = isolate::scratch(env.layout)?;
    let stage = Stage {
        dir: scratch.path(),
        prefix: "uv-",
        max_size: MAX_ARCHIVE,
    };
    let archive = env
        .release
        .download(&release.asset, stage, step)
        .await
        .map_err(UvError::Download)?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
        .map_err(io_failed("error creating uv destination directory"))?;
    // tempfile's directory, 0700, removed with everything left in it
    // (<https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.tempdir_in>).
    let staging = tempfile::Builder::new()
        .prefix(".uv-install-")
        .tempdir_in(dir)
        .map_err(io_failed("error creating uv staging directory"))?;
    // Decompressing up to twice 128 MiB is blocking work; sb's runtime has
    // one thread, which also draws the steps
    // (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>).
    let (from, into) = (archive.path().to_path_buf(), staging.path().to_path_buf());
    // The run's span goes along (cli-core's `spawn`).
    let staged = sb_cli_core::spawn::blocking(move || {
        extract(&from, &NAMES, &into, MAX_BINARY)?;
        Ok::<_, UvError>(NAMES.map(|name| into.join(name)))
    })
    .await
    // A panic in the extraction is resumed here, as `JoinError::into_panic`'s
    // example does (sb-host's `unpanicked`); the other `JoinError`, a
    // cancelled task, needs a runtime shut down under a polled future, which
    // sb's `block_on` never does
    // (<https://docs.rs/tokio/1.54.1/tokio/task/struct.JoinError.html#method.into_panic>).
    .unwrap_or_else(|err| std::panic::resume_unwind(err.into_panic()))?;
    drop(archive);
    let (first, second) = tokio::join!(
        version_of(env, &staged[0], NAMES[0], token),
        version_of(env, &staged[1], NAMES[1], token),
    );
    for (name, res) in [(NAMES[0], first), (NAMES[1], second)] {
        let found = res.map_err(|cause| UvError::Verify {
            name,
            cause: Box::new(cause),
        })?;
        if found != version {
            return Err(UvError::Staged {
                name,
                found,
                expected: version.to_owned(),
            });
        }
    }
    // Moved beside the targets first: release's `activate` renames
    // within one directory. Each is removed when dropped unless
    // activated.
    let mut ready = Vec::with_capacity(NAMES.len());
    for (staged, name) in staged.iter().zip(NAMES) {
        let file = tempfile::Builder::new()
            .prefix(&format!(".{name}-"))
            .tempfile_in(dir)
            .map_err(io_failed(format!(
                "error creating staged {name} activation file"
            )))?
            .into_temp_path();
        std::fs::rename(staged, &file).map_err(io_failed(format!(
            "error preparing staged {name} for activation"
        )))?;
        ready.push(file);
    }
    // Nothing awaits from the last probe on: a Ctrl-C now is seen by the
    // next step, with the verified binaries in place.
    for ((file, target), name) in ready.into_iter().zip(targets).zip(NAMES) {
        sb_release::activate(file, target, 0o755).map_err(|cause| UvError::Activate {
            name,
            version: version.to_owned(),
            cause,
        })?;
    }
    tracing::info!(version, "installed uv and uvx");
    Ok(())
}

/// An I/O failure of the install, after `what`.
fn io_failed(what: impl Into<String>) -> impl FnOnce(io::Error) -> UvError {
    let what = what.into();
    move |cause| UvError::Io { what, cause }
}

/// For each of `names`, the first entry of the gzip'd tar at `archive`
/// named `name` or ending in `/<name>`, written to `staging/<name>`
/// (created here, 0755), never to the entry's own path: a regular file
/// of 1 to `max` bytes, its written size its entry's (sb-go's
/// `extractUVBinary`). One pass over the archive takes them all, in the
/// archive's order; an error names the binary it is about, and one that
/// comes before an entry (opening, reading) the first still missing, as
/// a pass of its own would. Read with flate2's `MultiGzDecoder` (Go's
/// `gzip.Reader` reads concatenated members too,
/// <https://docs.rs/flate2/1.1.10/flate2/read/struct.MultiGzDecoder.html>)
/// and tar's `Archive::entries`
/// (<https://docs.rs/tar/0.4.46/tar/struct.Archive.html#method.entries>),
/// the name from `path_bytes`, which holds GNU and PAX long names
/// (<https://docs.rs/tar/0.4.46/tar/struct.Entry.html#method.path_bytes>).
fn extract(
    archive: &Path,
    names: &[&'static str],
    staging: &Path,
    max: u64,
) -> Result<(), UvError> {
    let mut missing = names.to_vec();
    let Some(&first) = missing.first() else {
        return Ok(());
    };
    let failed = |name, cause| UvError::Extract { name, cause };
    let file = File::open(archive).map_err(|cause| failed(first, ExtractError::Open(cause)))?;
    let mut gzip = flate2::read::MultiGzDecoder::new(file);
    // The header is parsed when the decoder is made; a bad one shows as
    // no header, its error on the first read
    // (<https://docs.rs/flate2/1.1.10/flate2/read/struct.MultiGzDecoder.html#method.header>).
    if gzip.header().is_none() {
        let cause = gzip
            .read(&mut [0])
            .err()
            .unwrap_or_else(|| io::Error::other("invalid gzip header"));
        return Err(failed(first, ExtractError::Gzip(cause)));
    }
    let mut tar = tar::Archive::new(gzip);
    let entries = tar
        .entries()
        .map_err(|cause| failed(first, ExtractError::Read(cause)))?;
    for entry in entries {
        let mut entry = entry.map_err(|cause| failed(missing[0], ExtractError::Read(cause)))?;
        let found = {
            let path = entry.path_bytes();
            missing.iter().position(|name| {
                *path == *name.as_bytes()
                    || path
                        .strip_suffix(name.as_bytes())
                        .is_some_and(|dir| dir.ends_with(b"/"))
            })
        };
        let Some(at) = found else {
            continue;
        };
        let name = missing.remove(at);
        write_entry(&mut entry, name, &staging.join(name), max)
            .map_err(|cause| failed(name, cause))?;
        if missing.is_empty() {
            return Ok(());
        }
    }
    let name = missing[0];
    Err(failed(name, ExtractError::NotFound { name }))
}

/// `entry`, named `name`, written to `staged`, with its checks.
fn write_entry<R: io::Read>(
    entry: &mut tar::Entry<'_, R>,
    name: &'static str,
    staged: &Path,
    max: u64,
) -> Result<(), ExtractError> {
    if !entry.header().entry_type().is_file() {
        return Err(ExtractError::NotRegular { name });
    }
    let size = entry.size();
    if size == 0 || size > max {
        return Err(ExtractError::Size { name, size });
    }
    // Why not tar's `Entry::unpack`
    // (<https://docs.rs/tar/0.4.46/tar/struct.Entry.html#method.unpack>):
    // it takes the archive's mode, replaces an existing file, sets the
    // mtime and has no text with the two sizes sb-go's mismatch names.
    // tar's entry reader stops at its size, so only a short read can
    // differ (sb-go reads `size + 1` to catch a longer one).
    //
    // Decompressed first into a scratch file beside `staged`, outside
    // cli-core's fork lock: sb never runs that file, so a child that
    // inherits its handle does no harm (tempfile's `NamedTempFile`,
    // removed when dropped,
    // <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html>).
    // Then `staged` is opened, filled by a local copy and closed under
    // the lock (cli-core's `copy_to_program`, as sb-release copies a
    // download), so no child sb starts meanwhile holds it open when its
    // probe runs it (ETXTBSY, `fork_lock`): the lock is held for a local
    // copy, not for the decompression's work. Why not the bytes in
    // memory: a write from memory still holds the lock for the whole
    // write, and holds the binary in memory, up to the 128 MiB cap.
    let parent = staged.parent().unwrap_or_else(|| Path::new("."));
    let mut scratch = tempfile::Builder::new()
        .prefix(&format!(".{name}-"))
        .tempfile_in(parent)
        .map_err(|cause| ExtractError::Scratch {
            name,
            dir: parent.to_path_buf(),
            cause,
        })?;
    let unpacked = io::copy(entry, scratch.as_file_mut()).map_err(ExtractError::Write)?;
    if unpacked != size {
        return Err(ExtractError::Mismatch {
            name,
            expected: size,
            written: unpacked,
        });
    }
    scratch
        .as_file_mut()
        .rewind()
        .map_err(ExtractError::Write)?;
    let ((), written) = sb_cli_core::fork_lock::copy_to_program(scratch.as_file_mut(), || {
        let out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(staged)?;
        Ok((out, ()))
    })
    .map_err(|err| match err {
        CopyError::Open(cause) => ExtractError::Create { name, cause },
        CopyError::Copy(cause) => ExtractError::Write(cause),
    })?;
    drop(scratch);
    // Synced through a handle of its own, so the sync holds no child
    // back: a read-only handle can be synced on Linux (fsync(2),
    // HISTORY: a writable one is System V Release 4's rule, "forbidden
    // by POSIX", <https://man7.org/linux/man-pages/man2/fsync.2.html>).
    File::open(staged)
        .and_then(|out| out.sync_all())
        .map_err(ExtractError::Sync)?;
    if written != size {
        return Err(ExtractError::Mismatch {
            name,
            expected: size,
            written,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
