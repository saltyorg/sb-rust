//! A generation's `manifest.json` (python-env spec, steps 4 and 11; sb-go's
//! `python/venv.go`, `Manifest`, `readManifest`, `writeManifest`): schema
//! 1, sb-go's fields in sb-go's order (69b968b's `requirements_unhashed`
//! last), so either binary reads the other's (decision 7).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The schema sb-go and sb write.
pub const SCHEMA: u32 = 1;

/// The file's name in a generation directory.
pub const FILE: &str = "manifest.json";

/// A generation's record, field for field sb-go's (venv.go:42-56). Serde
/// writes the fields in declaration order (sb-go's), and
/// `python_install` is left out when empty and `requirements_unhashed`
/// when false (Go's `omitempty`; serde's `default` and
/// `skip_serializing_if`, <https://serde.rs/field-attrs.html>).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub generation_id: String,
    pub python_version: String,
    pub python_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub python_install: String,
    pub uv_version: String,
    pub lock_sha256: String,
    pub saltbox_commit: String,
    pub created_at: String,
    pub exported_commands: Vec<String>,
    /// An install from a checkout without a pinned Python, unhashed
    /// (ADR-031, D7). A manifest without it was hashed: every manifest
    /// written before the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requirements_unhashed: bool,
}

/// Why a manifest couldn't be read, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("read generation manifest {}: {cause}", path.display())]
    Read { path: PathBuf, cause: io::Error },
    #[error("parse generation manifest {}: {cause}", path.display())]
    Parse {
        path: PathBuf,
        cause: serde_json::Error,
    },
}

/// What a manifest file holds, every field optional: a missing one makes
/// the generation unhealthy (spec, Testing Strategy), where Go's
/// `json.Unmarshal` would leave a zero value.
#[derive(Debug, Default, Deserialize)]
struct Stored {
    schema_version: Option<u32>,
    generation_id: Option<String>,
    python_version: Option<String>,
    python_path: Option<String>,
    python_install: Option<String>,
    uv_version: Option<String>,
    lock_sha256: Option<String>,
    saltbox_commit: Option<String>,
    created_at: Option<String>,
    exported_commands: Option<Vec<String>>,
    requirements_unhashed: Option<bool>,
}

impl Stored {
    /// The manifest, when every field but `python_install` and
    /// `requirements_unhashed` is there.
    fn complete(self) -> Option<Manifest> {
        Some(Manifest {
            schema_version: self.schema_version?,
            generation_id: self.generation_id?,
            python_version: self.python_version?,
            python_path: self.python_path?,
            python_install: self.python_install.unwrap_or_default(),
            uv_version: self.uv_version?,
            lock_sha256: self.lock_sha256?,
            saltbox_commit: self.saltbox_commit?,
            created_at: self.created_at?,
            exported_commands: self.exported_commands?,
            requirements_unhashed: self.requirements_unhashed.unwrap_or_default(),
        })
    }
}

/// The manifest in `generation` (sb-go's `readManifest`): `None` when a
/// field is missing. Read as a small regular file, never through a link
/// ([`crate::read_small`]): the generation is the Saltbox user's.
///
/// # Errors
///
/// [`ManifestError`] when it can't be read (a missing one's cause is
/// `NotFound`), isn't a regular file of at most 1 MiB in UTF-8, or isn't
/// JSON of the right shape.
pub fn read(generation: &Path) -> Result<Option<Manifest>, ManifestError> {
    let path = generation.join(FILE);
    let text = crate::read_small(&path)
        .and_then(|text| text.ok_or_else(|| io::ErrorKind::NotFound.into()))
        .map_err(|cause| ManifestError::Read {
            path: path.clone(),
            cause,
        })?;
    let stored: Stored =
        serde_json::from_str(&text).map_err(|cause| ManifestError::Parse { path, cause })?;
    Ok(stored.complete())
}

/// Why a manifest couldn't be written, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("encode generation manifest: {0}")]
    Encode(serde_json::Error),
    #[error("create generation manifest: {0}")]
    Create(io::Error),
    #[error("write generation manifest: {0}")]
    Write(io::Error),
    #[error("chmod generation manifest: {0}")]
    Chmod(io::Error),
    #[error("activate generation manifest: {0}")]
    Activate(io::Error),
    /// Its directory couldn't be synced after the rename (the manifest is
    /// in place).
    #[error("sync generation manifest's directory: {0}")]
    Sync(io::Error),
}

/// `manifest` into `generation` as sb-go's `writeManifest` writes it:
/// `json.MarshalIndent`'s two-space form and a newline (`serde_json`'s
/// pretty printer gives the same bytes, see the tests), through a
/// temporary `.manifest-*.json` beside it, mode 0644 set on the open file
/// (why not tempfile's `Builder::permissions`: the umask applies to it,
/// not to sb-go's chmod), then renamed over `manifest.json` (tempfile's `NamedTempFile::persist`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html#method.persist>),
/// the file synced before the rename and `generation` after it.
/// Go's encoder also escapes `<`, `>`, `&`, U+2028 and U+2029 in
/// strings; no field sb writes holds one (paths under `/srv`, versions, hex and command
/// names).
///
/// # Errors
///
/// [`WriteError`]: the first part that fails; the temporary file goes.
pub fn write(generation: &Path, manifest: &Manifest) -> Result<(), WriteError> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let mut text = serde_json::to_string_pretty(manifest).map_err(WriteError::Encode)?;
    text.push('\n');
    let mut file = tempfile::Builder::new()
        .prefix(".manifest-")
        .suffix(".json")
        .tempfile_in(generation)
        .map_err(WriteError::Create)?;
    file.write_all(text.as_bytes()).map_err(WriteError::Write)?;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o644))
        .map_err(WriteError::Chmod)?;
    // Synced before the rename and the directory after it, so a power
    // loss leaves the old manifest or the whole new one, never an empty
    // file under the name (fsync(2),
    // <https://man7.org/linux/man-pages/man2/fsync.2.html>; as
    // sb-config's migration writes).
    file.as_file().sync_all().map_err(WriteError::Write)?;
    file.persist(generation.join(FILE))
        .map_err(|err| WriteError::Activate(err.error))?;
    std::fs::File::open(generation)
        .and_then(|dir| dir.sync_all())
        .map_err(WriteError::Sync)
}

/// Write `manifest` into the already-open generation directory descriptor
/// `dir` through `/proc/self/fd/<fd>`, so a symlink swapped in at the
/// generation's path after [`crate::activate::still_made`] cannot redirect
/// the manifest write (same `/proc/self/fd` pinning as
/// `activate::remove_entry`).
///
/// # Errors
///
/// [`WriteError`]: the first part that fails; the temporary file goes.
pub(crate) fn write_in(dir: &std::os::fd::OwnedFd, manifest: &Manifest) -> Result<(), WriteError> {
    use std::os::fd::AsRawFd as _;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    write(&pinned, manifest)
}

#[cfg(test)]
mod tests;
