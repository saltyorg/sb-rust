//! The isolated child (python-env spec, "Child isolation"; sb-go's
//! `python/runtime.go`, bb69839; decision 11): every uv, Python and
//! entry-point child gets sb-go's environment rules, rebuilt on sb-exec's
//! `Cmd`. The rules are a pure function of the caller's environment
//! ([`changes`]); [`Env::isolated`] applies them to a `Cmd` with a fresh
//! scratch `TMPDIR`.
//!
//! The caller's environment is changed, not replaced: the variables the
//! rules drop are removed one by one, so the run log names only what
//! changed (exec's `Cmd::env_clear` would log every variable sb has).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

use sb_exec::Cmd;
use tempfile::TempDir;

use crate::Env;

/// sb-go's `standardSystemPath`.
const SYSTEM_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// The scratch directory's prefix (spec, difference 9).
const SCRATCH_PREFIX: &str = "sb-python-";

/// The empty Ansible config an `ansible` check gets, in its scratch
/// directory.
const ANSIBLE_CONFIG: &str = "ansible.cfg";

/// Which rules a child gets (sb-go's `managedCommandKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind<'a> {
    /// uv or uvx: `--no-config` first and `UV_CACHE_DIR`. `cache` creates
    /// the cache directory first (every uv call but a `--version` probe,
    /// as sb-go's `isVersionProbe`).
    Uv { cache: bool },
    /// A Python interpreter: `-I` first.
    Python,
    /// A venv's entry point (`ansible`, `certbot`, `apprise`): run in the
    /// venv, its `bin` first in `PATH`, user site and the script's
    /// directory off `sys.path`; `ansible` also with every `ANSIBLE_*`
    /// variable removed and an empty `ANSIBLE_CONFIG`.
    Entrypoint { venv: &'a Path, ansible: bool },
}

/// Why an isolated child couldn't be prepared, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum IsolateError {
    /// A relative certificate path needs the caller's working directory,
    /// which couldn't be read.
    #[error(
        "resolve {name} relative to current working directory: read current working directory for relative managed Python path: {cause}"
    )]
    CallerDir { name: String, cause: io::Error },
    /// The scratch `TMPDIR` couldn't be made.
    #[error("create managed Python scratch directory in {}: {cause}", dir.display())]
    Scratch { dir: PathBuf, cause: io::Error },
    /// uv's cache directory couldn't be made.
    #[error("create managed uv cache {}: {cause}", dir.display())]
    Cache { dir: PathBuf, cause: io::Error },
    /// The empty Ansible config of an `ansible` health check couldn't be
    /// written.
    #[error("create isolated Ansible config {}: {cause}", path.display())]
    AnsibleConfig { path: PathBuf, cause: io::Error },
}

/// A child with its rules applied, and the scratch directory it uses as
/// `TMPDIR`, removed when this is dropped (after the call).
#[derive(Debug)]
pub(crate) struct Isolated {
    pub(crate) cmd: Cmd,
    scratch: TempDir,
}

impl Isolated {
    /// The scratch directory (tests).
    #[cfg(test)]
    fn scratch_path(&self) -> &Path {
        self.scratch.path()
    }

    /// The command with `more` applied (its own arguments, a timeout).
    #[must_use]
    pub(crate) fn map(self, more: impl FnOnce(Cmd) -> Cmd) -> Self {
        Self {
            cmd: more(self.cmd),
            scratch: self.scratch,
        }
    }
}

/// The environment changes for one child: the caller's variables removed,
/// then the ones set (a set name is never also in `removed`).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) removed: Vec<String>,
    pub(crate) set: BTreeMap<String, String>,
}

/// What a child inherits that would steer it away from sb's own setup
/// (sb-go's `filteredManagedEnvironmentName`): uv's, pip's, Python's,
/// virtualenv's and conda's variables, but uv's two TLS choices, which
/// the host's certificate setup may need. sb-go kept `UV_NATIVE_TLS` where
/// `UV_TLS_CA_STORE` is here: uv 0.14.0 no longer reads the first and has
/// the second in its place
/// (<https://docs.astral.sh/uv/reference/environment/#uv_tls_ca_store>).
fn dropped(name: &str) -> bool {
    if name == "UV_SYSTEM_CERTS" || name == "UV_TLS_CA_STORE" {
        return false;
    }
    name == "UV"
        || name == "__PYVENV_LAUNCHER__"
        || ["UV_", "PIP_", "PYTHON", "VIRTUAL_ENV", "CONDA_", "_CONDA_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// A variable holding one certificate file (sb-go's
/// `isCertificatePathEnvironment`).
fn certificate_file(name: &str) -> bool {
    matches!(
        name,
        "SSL_CERT_FILE" | "SSL_CLIENT_CERT" | "REQUESTS_CA_BUNDLE" | "CURL_CA_BUNDLE"
    )
}

/// The rules for `kind` over the caller's variables `parent` (sb-go's
/// `managedEnvironment` and `run`): dropped variables removed; a relative
/// certificate path (each entry of `SSL_CERT_DIR`'s list) made absolute
/// against `caller_dir`, read only when one needs it; then `PWD`, `PATH`
/// and the scratch `TMPDIR`, `TMP` and `TEMP`; uv's cache; an entry
/// point's `PATH`, `PYTHONNOUSERSITE` and `PYTHONSAFEPATH`; an `ansible`
/// check's empty config. A variable whose name or value isn't UTF-8 is
/// left as it is: exec's `Cmd` names variables with `String`s (none of the
/// dropped names can be one on a host sb runs on).
pub(crate) fn changes(
    kind: Kind<'_>,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
    mut caller_dir: impl FnMut() -> io::Result<PathBuf>,
    scratch: &Path,
    cache: &Path,
) -> Result<Changes, IsolateError> {
    let ansible = matches!(kind, Kind::Entrypoint { ansible: true, .. });
    let mut changes = Changes::default();
    let mut absolute = |name: &str, path: &str| -> Result<String, IsolateError> {
        if path.is_empty() || Path::new(path).is_absolute() {
            return Ok(path.to_string());
        }
        let dir = caller_dir().map_err(|cause| IsolateError::CallerDir {
            name: name.to_string(),
            cause,
        })?;
        Ok(dir.join(path).to_string_lossy().into_owned())
    };
    for (name, value) in parent {
        let Some(name) = name.to_str() else { continue };
        if dropped(name) || (ansible && name.starts_with("ANSIBLE_")) {
            changes.removed.push(name.to_string());
            continue;
        }
        let Some(value) = value.to_str() else {
            continue;
        };
        let resolved = if certificate_file(name) {
            absolute(name, value)?
        } else if name == "SSL_CERT_DIR" {
            let mut list = Vec::new();
            for path in value.split(':') {
                list.push(absolute(name, path)?);
            }
            list.join(":")
        } else {
            continue;
        };
        if resolved != value {
            changes.set.insert(name.to_string(), resolved);
        }
    }
    let config = scratch.join(ANSIBLE_CONFIG).to_string_lossy().into_owned();
    let scratch = scratch.to_string_lossy().into_owned();
    let mut set = |name: &str, value: String| {
        changes.set.insert(name.to_string(), value);
    };
    let cwd = match kind {
        Kind::Entrypoint { venv, .. } => venv.to_string_lossy().into_owned(),
        Kind::Uv { .. } | Kind::Python => "/".to_string(),
    };
    set("PWD", cwd);
    set("PATH", SYSTEM_PATH.to_string());
    set("TMPDIR", scratch.clone());
    set("TMP", scratch.clone());
    set("TEMP", scratch.clone());
    match kind {
        Kind::Uv { .. } => set("UV_CACHE_DIR", cache.to_string_lossy().into_owned()),
        Kind::Python => {}
        Kind::Entrypoint { venv, .. } => {
            set("PYTHONNOUSERSITE", "1".to_string());
            set("PYTHONSAFEPATH", "1".to_string());
            let bin = venv.join("bin");
            set("PATH", format!("{}:{SYSTEM_PATH}", bin.to_string_lossy()));
        }
    }
    if ansible {
        set("ANSIBLE_CONFIG", config);
    }
    let set = &changes.set;
    changes.removed.retain(|name| !set.contains_key(name));
    Ok(changes)
}

impl Env<'_> {
    /// `program` as a `kind` child: the rules over sb's own environment
    /// ([`changes`]), its working directory (`/`, an entry point's venv),
    /// `--no-config` (uv) or `-I` (Python) first, and a fresh scratch
    /// directory under the layout's `scratch`, 0700 as sb-go's
    /// `os.MkdirTemp` makes it (tempfile's `Builder`,
    /// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.tempdir_in>
    /// and
    /// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html#method.permissions>:
    /// a directory is 0777 less the umask otherwise), that lives as long
    /// as the returned [`Isolated`]. uv's cache is made 0755 whatever the
    /// umask, as sb-go's `os.MkdirAll(cacheDir, 0o755)` (std's
    /// `DirBuilderExt::mode`,
    /// <https://doc.rust-lang.org/std/os/unix/fs/trait.DirBuilderExt.html#tymethod.mode>).
    ///
    /// # Errors
    ///
    /// [`IsolateError`] when the scratch directory, uv's cache or an
    /// `ansible` check's config can't be made, or a relative certificate
    /// path can't be resolved.
    pub(crate) fn isolated(
        &self,
        kind: Kind<'_>,
        program: &Path,
    ) -> Result<Isolated, IsolateError> {
        self.isolated_from(kind, program, std::env::vars_os(), std::env::current_dir)
    }

    /// [`Env::isolated`] over `parent` and `caller_dir` in place of sb's
    /// own environment and working directory (the tests seed them).
    fn isolated_from(
        &self,
        kind: Kind<'_>,
        program: &Path,
        parent: impl IntoIterator<Item = (OsString, OsString)>,
        caller_dir: impl FnMut() -> io::Result<PathBuf>,
    ) -> Result<Isolated, IsolateError> {
        let layout = self.layout;
        if let Kind::Uv { cache: true } = kind {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o755)
                .create(&layout.uv_cache)
                .map_err(|cause| IsolateError::Cache {
                    dir: layout.uv_cache.clone(),
                    cause,
                })?;
        }
        let scratch = scratch(layout)?;
        let changes = changes(kind, parent, caller_dir, scratch.path(), &layout.uv_cache)?;
        let mut cmd = Cmd::new(program.as_os_str());
        cmd = match kind {
            Kind::Uv { .. } => cmd.cwd("/").arg("--no-config"),
            Kind::Python => cmd.cwd("/").arg("-I"),
            Kind::Entrypoint { venv, ansible } => {
                if ansible {
                    let path = scratch.path().join(ANSIBLE_CONFIG);
                    write_private(&path)
                        .map_err(|cause| IsolateError::AnsibleConfig { path, cause })?;
                }
                cmd.cwd(venv)
            }
        };
        for name in changes.removed {
            cmd = cmd.env_remove(name);
        }
        for (name, value) in changes.set {
            cmd = cmd.env(name, value);
        }
        Ok(Isolated { cmd, scratch })
    }
}

/// A fresh scratch directory under `layout.scratch`, 0700 (sb-go's
/// `newScratch`): each child's `TMPDIR`, and the uv archive's download
/// (spec, step 2). Removed when dropped.
///
/// # Errors
///
/// [`IsolateError::Scratch`] when it can't be made.
pub(crate) fn scratch(layout: &crate::Layout) -> Result<TempDir, IsolateError> {
    tempfile::Builder::new()
        .prefix(SCRATCH_PREFIX)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&layout.scratch)
        .map_err(|cause| IsolateError::Scratch {
            dir: layout.scratch.clone(),
            cause,
        })
}

/// An empty file only its owner reads (sb-go writes it 0600), made new
/// (std's `OpenOptionsExt::mode`,
/// <https://doc.rust-lang.org/std/os/unix/fs/trait.OpenOptionsExt.html#tymethod.mode>).
fn write_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

#[cfg(test)]
mod tests;
