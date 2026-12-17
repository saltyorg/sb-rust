//! The venv's command wrappers (python-env spec, steps 12 and 14; sb-go's
//! `python/wrappers.go`): one small shell script per exported command in
//! `/usr/local/bin`, byte for byte sb-go's, so either binary recognises
//! and replaces the other's (decision 7).

use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use tempfile::TempPath;

use crate::Layout;

/// A wrapper's first two lines: what marks it as sb's (or sb-go's).
const HEADER: &str = "#!/bin/sh\n# Managed by sb-go Saltbox venv\n";

/// Why a wrapper couldn't be written or removed, in sb-go's words.
#[derive(Debug, thiserror::Error)]
pub enum WrapperError {
    /// A command name that isn't a venv command's ([`exported`]).
    #[error("unsafe venv command name {0:?}")]
    UnsafeName(String),
    #[error("create wrapper for {}: {cause}", path.display())]
    Create { path: PathBuf, cause: io::Error },
    #[error("write wrapper for {}: {cause}", path.display())]
    Write { path: PathBuf, cause: io::Error },
    #[error("activate wrapper {}: {cause}", path.display())]
    Activate { path: PathBuf, cause: io::Error },
    #[error("remove stale wrapper {}: {cause}", path.display())]
    Remove { path: PathBuf, cause: io::Error },
    #[error("read wrapper {}: {cause}", path.display())]
    Inspect { path: PathBuf, cause: io::Error },
    /// The set failed, and putting it back left wrappers out: `restore`
    /// names each, and where a replaced one's old copy is kept.
    #[error("{failed}; {restore}")]
    NotRestored {
        failed: Box<WrapperError>,
        restore: String,
    },
}

/// Whether `name` is a venv command's (python-env spec, step 10):
/// `ansible*`, `certbot` or `apprise`, every byte an ASCII letter or
/// digit, `.`, `_` or `-`. The wrapper's `exec` line holds the name
/// unquoted, as sb-go's does, so such a name is one shell word with
/// nothing to expand; and only the venv's own commands get a wrapper in
/// a folder that holds other programs (sb, uv). Every command Saltbox's
/// requirements export is one (ansible-core's, ansible-lint's,
/// `ansible-community`, certbot, apprise). Why not quoting the name with
/// shlex's `try_quote`
/// (<https://docs.rs/shlex/2.0.1/shlex/fn.try_quote.html>): it lets `/`
/// and wider punctuation through, and the name is also the wrapper's file
/// name in `/usr/local/bin`; the text also stays sb-go's byte for byte
/// (decision 7).
pub(crate) fn exported(name: &str) -> bool {
    (name.starts_with("ansible") || name == "certbot" || name == "apprise")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// `name`'s wrapper path in `dir`, refusing a name that isn't a venv
/// command's ([`exported`]; sb-go's `wrapperPath` refuses only a name
/// that isn't one plain file name, `filepath.Base(name) != name`, or has
/// a line break).
fn wrapper_path(dir: &Path, name: &str) -> Result<PathBuf, WrapperError> {
    if exported(name) {
        Ok(dir.join(name))
    } else {
        Err(WrapperError::UnsafeName(name.to_string()))
    }
}

/// sb-go's wrapper text for `name` (wrappers.go:75-86), with the layout's
/// active venv (`/srv/ansible/venv` in production).
fn content(layout: &Layout, name: &str) -> String {
    let active = layout.active_venv.display();
    format!(
        "{HEADER}venv_bin=$(/usr/bin/readlink -f {active}/bin) || exit 1\n\
         PATH=\"${{venv_bin}}${{PATH:+:${{PATH}}}}\"\nexport PATH\n\
         exec {active}/bin/{name} \"$@\"\n"
    )
}

/// Write the wrapper of each of `names` into the layout's wrapper
/// directory (sb-go's `installWrappers`), all or none: [`publish`], then
/// the old wrappers' copies dropped ([`Published::commit`]).
///
/// # Errors
///
/// As [`publish`], which leaves every wrapper as it was.
pub fn write_all(layout: &Layout, names: &[String]) -> Result<(), WrapperError> {
    publish(layout, names).map(Published::commit)
}

/// The wrappers of `names` put in place as one set (spec, step 12): each
/// written to a temporary file beside it first (`.sb-wrapper-*`,
/// tempfile's `Builder`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html>), mode
/// 0755 set on the open file (why not `Builder::permissions`: the umask
/// applies to it); then each existing wrapper kept as a hard link beside
/// it (std's `hard_link`, which doesn't follow a link,
/// <https://doc.rust-lang.org/std/fs/fn.hard_link.html>, named by
/// tempfile's `Builder::make_in`); and only then each temporary file
/// renamed over its wrapper (`TempPath::persist`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.persist>).
/// A failure at any point removes the temporary files and puts back the
/// wrappers already renamed (sb-go replaced them one by one, leaving the
/// earlier ones replaced). The returned set keeps the old wrappers' copies
/// until it is committed or rolled back. First, `.sb-wrapper-*` entries
/// a crash left in the folder are removed ([`sweep`]).
///
/// # Errors
///
/// [`WrapperError`]: the first name that's unsafe, a wrapper path that's
/// a directory or can't be looked up, or the first file that can't be
/// written, kept or renamed; [`WrapperError::NotRestored`] around it when
/// a wrapper then couldn't be put back.
pub(crate) fn publish(layout: &Layout, names: &[String]) -> Result<Published, WrapperError> {
    publish_with(layout, names, |temporary, path| {
        temporary.persist(path).map_err(|err| err.error)
    })
}

/// [`publish`] with the final rename given (a test's seam for a rename
/// that fails partway through the set, as `activate_with`'s).
fn publish_with(
    layout: &Layout,
    names: &[String],
    mut rename: impl FnMut(TempPath, &Path) -> io::Result<()>,
) -> Result<Published, WrapperError> {
    sweep(&layout.wrappers);
    let mut written = Vec::with_capacity(names.len());
    for name in names {
        let path = wrapper_path(&layout.wrappers, name)?;
        let text = content(layout, name);
        if sb_cli_core::config::file_matches_nofollow(&path, 0o755, text.as_bytes()) {
            continue;
        }
        let temporary = write_temporary(layout, &text, &path)?;
        written.push((path, temporary));
    }
    let mut kept = Vec::with_capacity(written.len());
    for (path, _) in &written {
        kept.push(keep_old(&layout.wrappers, path)?);
    }
    let mut published = Published {
        replaced: Vec::with_capacity(written.len()),
    };
    let mut failed = None;
    for ((path, temporary), old) in written.into_iter().zip(kept) {
        if let Err(cause) = rename(temporary, &path) {
            failed = Some(WrapperError::Activate { path, cause });
            break;
        }
        published.replaced.push((path, old));
    }
    // The renames made durable: the folder synced once after the set
    // (fsync(2) on the directory), its failure the set's, put back.
    if failed.is_none()
        && !published.replaced.is_empty()
        && let Err(cause) = std::fs::File::open(&layout.wrappers).and_then(|dir| dir.sync_all())
    {
        failed = Some(WrapperError::Activate {
            path: layout.wrappers.clone(),
            cause,
        });
    }
    if let Some(failed) = failed {
        return Err(match published.rollback() {
            Ok(()) => failed,
            Err(restore) => WrapperError::NotRestored {
                failed: Box::new(failed),
                restore,
            },
        });
    }
    Ok(published)
}

/// The `.sb-wrapper-*` entries in `dir` removed, each logged: the
/// temporary files and old wrappers' copies a crash between a set's renames
/// left (sb's own names, from tempfile's `Builder::prefix`). Under
/// cli-core's fork lock, as the writes. A folder that can't be listed is
/// left to the write that follows, whose error names it; an entry that
/// can't be removed is logged and left.
fn sweep(dir: &Path) {
    sb_cli_core::fork_lock::writing(|| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_name().as_bytes().starts_with(b".sb-wrapper-") {
                continue;
            }
            let path = entry.path();
            match std::fs::remove_file(&path) {
                Ok(()) => tracing::info!(path = %path.display(), "removed a leftover wrapper file"),
                Err(err) => {
                    tracing::warn!(%err, path = %path.display(), "could not remove a leftover wrapper file");
                }
            }
        }
    });
}

/// `text` in a new temporary file beside `path`, mode 0755.
fn write_temporary(layout: &Layout, text: &str, path: &Path) -> Result<TempPath, WrapperError> {
    // Opened, written and closed (`into_temp_path` closes it,
    // <https://docs.rs/tempfile/3.27.0/tempfile/struct.NamedTempFile.html#method.into_temp_path>)
    // under cli-core's fork lock, so no child sb starts meanwhile holds it
    // open when sb runs ansible-playbook through it (ETXTBSY,
    // `fork_lock`).
    sb_cli_core::fork_lock::writing(|| {
        let mut file = tempfile::Builder::new()
            .prefix(".sb-wrapper-")
            .tempfile_in(&layout.wrappers)
            .map_err(|cause| WrapperError::Create {
                path: path.to_path_buf(),
                cause,
            })?;
        // Synced before it is renamed into place ([`publish_with`] syncs
        // the folder after), so a power loss never leaves an empty
        // wrapper under the name (fsync(2),
        // <https://man7.org/linux/man-pages/man2/fsync.2.html>).
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| {
                file.as_file()
                    .set_permissions(std::fs::Permissions::from_mode(0o755))
            })
            .and_then(|()| file.as_file().sync_all());
        written.map_err(|cause| WrapperError::Write {
            path: path.to_path_buf(),
            cause,
        })?;
        Ok(file.into_temp_path())
    })
}

/// The entry at `path` kept as a hard link beside it, removed when the
/// returned path drops; none when nothing is there. A directory is
/// refused: a wrapper never replaces one.
fn keep_old(dir: &Path, path: &Path) -> Result<Option<TempPath>, WrapperError> {
    let failed = |cause| WrapperError::Activate {
        path: path.to_path_buf(),
        cause,
    };
    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(failed(err)),
        Ok(meta) if meta.is_dir() => {
            return Err(failed(io::Error::from(rustix::io::Errno::ISDIR)));
        }
        Ok(_) => {}
    }
    tempfile::Builder::new()
        .prefix(".sb-wrapper-")
        .make_in(dir, |copy| std::fs::hard_link(path, copy))
        .map(|kept| Some(kept.into_temp_path()))
        .map_err(failed)
}

/// A wrapper set in place, with what each wrapper replaced kept until
/// [`Published::commit`] drops it or [`Published::rollback`] puts it back.
/// Dropped without either, it is committed: each copy is a `TempPath`,
/// removed on drop, only without [`Published::commit`]'s log line for one
/// that can't be.
#[derive(Debug)]
#[must_use = "commit the set or roll it back"]
pub(crate) struct Published {
    /// Each wrapper renamed into place, in order, with the hard link to
    /// the entry it replaced (none where there was none).
    replaced: Vec<(PathBuf, Option<TempPath>)>,
}

impl Published {
    /// Keep the new set: the old wrappers' copies are removed. One that
    /// can't be is left as a `.sb-wrapper-*` file, and the run log names
    /// it.
    pub(crate) fn commit(self) {
        for (_, old) in self.replaced {
            if let Some(old) = old {
                let left = old.to_path_buf();
                if let Err(err) = old.close() {
                    tracing::warn!(%err, path = %left.display(), "could not remove an old wrapper's copy");
                }
            }
        }
    }

    /// Put every wrapper back as it was, latest first: a replaced one
    /// renamed back from its copy, a new one removed. A step that fails
    /// is logged and the rest go on; a replaced wrapper's copy is then
    /// kept (`TempPath::keep`,
    /// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.keep>),
    /// so its old bytes aren't lost.
    ///
    /// # Errors
    ///
    /// What couldn't be put back, each wrapper with its cause and where
    /// its old copy is kept, for the caller's error.
    pub(crate) fn rollback(self) -> Result<(), String> {
        let mut failures = Vec::new();
        for (path, old) in self.replaced.into_iter().rev() {
            let failure = match old {
                Some(old) => old.persist(&path).err().map(|err| {
                    let copy = match err.path.keep() {
                        Ok(copy) => format!("its old copy is kept at {}", copy.display()),
                        Err(kept) => format!("its old copy is lost: {}", kept.error),
                    };
                    format!(
                        "could not put back {}: {}; {copy}",
                        path.display(),
                        err.error
                    )
                }),
                None => std::fs::remove_file(&path).err().map(|err| {
                    format!("could not remove the new wrapper {}: {err}", path.display())
                }),
            };
            if let Some(failure) = failure {
                tracing::warn!(failure, "could not put a wrapper back");
                failures.push(failure);
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
}

/// Whether the file at `path` starts with the exact two-line header
/// (sb-go's `isManagedWrapper`): a missing or shorter file isn't one.
/// Opened as [`publish_with`]'s check opens a wrapper (cli-core's
/// `file_matches_nofollow`): never through a link at `path`
/// (`O_NOFOLLOW`), without blocking on a FIFO (`O_NONBLOCK`) or taking a
/// terminal (`O_NOCTTY`), and only a regular file, checked on the handle
/// (rustix's `open`, <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>).
/// A link isn't one (`ELOOP`): sb writes its wrappers as regular files,
/// so the link stays, as a user's own script does (sb-go followed it and
/// removed the link when its target carried the header). Anything else
/// that isn't a regular file (a directory, a FIFO) is the read error, as
/// sb-go's read of a directory was.
fn managed(path: &Path) -> Result<bool, WrapperError> {
    use rustix::fs::{Mode, OFlags};
    let inspect = |cause| WrapperError::Inspect {
        path: path.to_path_buf(),
        cause,
    };
    let flags = crate::verify::READ.union(OFlags::NOFOLLOW);
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => std::fs::File::from(fd),
        Err(rustix::io::Errno::NOENT | rustix::io::Errno::LOOP) => return Ok(false),
        Err(errno) => return Err(inspect(errno.into())),
    };
    if !file.metadata().map_err(inspect)?.is_file() {
        return Err(inspect(io::Error::other("not a regular file")));
    }
    let mut head = Vec::with_capacity(HEADER.len());
    file.take(HEADER.len() as u64)
        .read_to_end(&mut head)
        .map_err(|cause| WrapperError::Inspect {
            path: path.to_path_buf(),
            cause,
        })?;
    Ok(head == HEADER.as_bytes())
}

/// Remove the wrappers `previous` listed and `current` doesn't, each only
/// when it carries the header (sb-go's `removeStaleWrappers`): a user's own
/// script of the same name stays.
///
/// # Errors
///
/// [`WrapperError`]: an unsafe name, or a wrapper that can't be read or
/// removed.
pub fn remove_stale(
    layout: &Layout,
    previous: &[String],
    current: &[String],
) -> Result<(), WrapperError> {
    for name in previous.iter().filter(|name| !current.contains(name)) {
        let path = wrapper_path(&layout.wrappers, name)?;
        if managed(&path)? {
            std::fs::remove_file(&path).map_err(|cause| WrapperError::Remove { path, cause })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sb-go's wrapper for `ansible-lint`, byte for byte
    /// (wrappers.go:75-86 with layout.AnsibleVenvPath).
    const SB_GO_ANSIBLE_LINT: &str = "#!/bin/sh\n\
        # Managed by sb-go Saltbox venv\n\
        venv_bin=$(/usr/bin/readlink -f /srv/ansible/venv/bin) || exit 1\n\
        PATH=\"${venv_bin}${PATH:+:${PATH}}\"\n\
        export PATH\n\
        exec /srv/ansible/venv/bin/ansible-lint \"$@\"\n";

    #[test]
    fn the_wrapper_is_sb_gos_byte_for_byte() {
        assert_eq!(
            content(&Layout::saltbox(), "ansible-lint"),
            SB_GO_ANSIBLE_LINT
        );
    }

    fn tree() -> (tempfile::TempDir, Layout) {
        let dir = tempfile::tempdir().expect("tempdir");
        let layout = Layout::under(dir.path());
        std::fs::create_dir_all(&layout.wrappers).expect("bin");
        (dir, layout)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(ToString::to_string).collect()
    }

    /// Each wrapper is written under cli-core's fork lock: never while a
    /// child starts, which would inherit its write handle (ETXTBSY when
    /// sb runs ansible-playbook through it).
    #[test]
    fn a_wrapper_is_not_written_while_a_child_starts() {
        let (_dir, layout) = tree();
        let layout = sb_cli_core::testing::waits_for_a_fork(move || {
            write_all(&layout, &names(&["ansible"])).map(|()| layout)
        })
        .expect("written");
        let text = std::fs::read_to_string(layout.wrappers.join("ansible")).expect("wrapper");
        assert_eq!(text, content(&layout, "ansible"));
    }

    #[test]
    fn wrappers_are_written_0755_over_the_old_ones() {
        let (_dir, layout) = tree();
        let path = layout.wrappers.join("ansible");
        std::fs::write(&path, "old").expect("old");
        write_all(&layout, &names(&["ansible", "certbot"])).expect("written");
        for name in ["ansible", "certbot"] {
            let path = layout.wrappers.join(name);
            let text = std::fs::read_to_string(&path).expect("wrapper");
            assert_eq!(text, content(&layout, name));
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o7777, 0o755);
        }
        // No temporary file left beside them.
        let left: Vec<_> = std::fs::read_dir(&layout.wrappers)
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }

    /// The entries of the wrapper directory: each name with its bytes (a
    /// link's target, a directory's as none) and inode.
    fn entries(layout: &Layout) -> Vec<(String, Option<Vec<u8>>, u64)> {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::MetadataExt as _;
        let mut found: Vec<_> = std::fs::read_dir(&layout.wrappers)
            .expect("list")
            .map(|entry| {
                let entry = entry.expect("entry");
                let meta = entry.metadata().expect("meta");
                let bytes = if meta.is_symlink() {
                    let target = std::fs::read_link(entry.path()).expect("link");
                    Some(target.as_os_str().as_bytes().to_vec())
                } else {
                    (!meta.is_dir()).then(|| std::fs::read(entry.path()).expect("read"))
                };
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    bytes,
                    meta.ino(),
                )
            })
            .collect();
        found.sort();
        found
    }

    /// A rename that fails at the last wrapper puts every earlier one
    /// back: a replaced wrapper is the same file again, byte for byte, and
    /// a new one is gone; no temporary file or copy is left.
    #[test]
    fn a_failure_at_the_last_wrapper_puts_every_earlier_one_back() {
        let (_dir, layout) = tree();
        std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
        std::fs::write(layout.wrappers.join("certbot"), "old certbot").expect("old");
        let before = entries(&layout);
        let set = names(&["ansible", "ansible-new", "certbot"]);
        let mut renamed = Vec::new();
        let err = publish_with(&layout, &set, |temporary, path| {
            if path.ends_with("certbot") {
                // Every earlier wrapper is in place, new, at this point.
                for name in ["ansible", "ansible-new"] {
                    let text = std::fs::read_to_string(layout.wrappers.join(name)).expect("new");
                    assert_eq!(text, content(&layout, name));
                }
                return Err(io::Error::from_raw_os_error(28));
            }
            renamed.push(path.to_path_buf());
            temporary.persist(path).map_err(|err| err.error)
        })
        .expect_err("no space");
        assert_eq!(renamed.len(), 2);
        let path = layout.wrappers.join("certbot");
        assert_eq!(
            err.to_string(),
            format!(
                "activate wrapper {}: No space left on device (os error 28)",
                path.display()
            )
        );
        assert_eq!(entries(&layout), before);
    }

    /// A directory at the last wrapper's path stops the set before any
    /// wrapper is replaced.
    #[test]
    fn a_directory_at_the_last_wrapper_replaces_none() {
        let (_dir, layout) = tree();
        std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
        std::fs::create_dir(layout.wrappers.join("certbot")).expect("dir");
        let before = entries(&layout);
        let err = write_all(&layout, &names(&["ansible", "certbot"])).expect_err("a directory");
        assert!(
            matches!(&err, WrapperError::Activate { path, cause }
                if path.ends_with("certbot") && cause.raw_os_error() == Some(21)),
            "{err:?}"
        );
        assert_eq!(entries(&layout), before);
    }

    /// A set rolled back after it was put in place (the activation
    /// failed) is the old one again; a committed one leaves no copy.
    #[test]
    fn a_published_set_rolls_back_or_commits() {
        let (_dir, layout) = tree();
        std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
        std::os::unix::fs::symlink("elsewhere", layout.wrappers.join("certbot")).expect("link");
        let before = entries(&layout);
        let set = names(&["ansible", "certbot", "ansible-new"]);
        publish(&layout, &set)
            .expect("published")
            .rollback()
            .expect("all put back");
        assert_eq!(entries(&layout), before);
        publish(&layout, &set).expect("published").commit();
        let after = entries(&layout);
        assert_eq!(after.len(), 3, "{after:?}");
        for (name, bytes, _) in after {
            assert_eq!(bytes, Some(content(&layout, &name).into_bytes()), "{name}");
        }
    }

    /// This thread's log records, written by the one global subscriber
    /// [`capture`] installs.
    struct ThreadCapture;

    thread_local! {
        static CAPTURE: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
    }

    impl io::Write for ThreadCapture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            CAPTURE.with_borrow_mut(|buffer| {
                if let Some(buffer) = buffer {
                    buffer.extend_from_slice(bytes);
                }
            });
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Runs `body` with this thread's log records captured, and returns
    /// its result with their text, as sb-host's apt sources tests do: one
    /// global subscriber for the test binary, installed once
    /// (<https://docs.rs/tracing/0.1.44/tracing/subscriber/fn.set_global_default.html>),
    /// because callsite interest is process-wide and a scoped one can
    /// miss records another thread's test cached as "never"
    /// (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).
    /// No other test in this binary installs a subscriber.
    fn capture<T>(body: impl FnOnce() -> T) -> (T, String) {
        static GLOBAL: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        GLOBAL.get_or_init(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(|| ThreadCapture)
                .with_ansi(false)
                .finish();
            tracing::subscriber::set_global_default(subscriber)
                .expect("the only global subscriber");
        });
        CAPTURE.set(Some(Vec::new()));
        let result = body();
        let bytes = CAPTURE.take().unwrap_or_default();
        (result, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The `.sb-wrapper-*` entries in the wrapper directory.
    fn leftovers(layout: &Layout) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&layout.wrappers)
            .expect("list")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".sb-wrapper-"))
            })
            .collect();
        found.sort();
        found
    }

    /// A wrapper that can't be put back keeps its old copy, and the
    /// error names both the first failure and the wrapper left out, with
    /// where its copy is.
    #[test]
    fn a_wrapper_that_cant_be_put_back_keeps_its_copy_and_is_in_the_error() {
        let (_dir, layout) = tree();
        let ansible = layout.wrappers.join("ansible");
        std::fs::write(&ansible, "old ansible").expect("old");
        let set = names(&["ansible", "certbot"]);
        let err = publish_with(&layout, &set, |temporary, path| {
            if path.ends_with("certbot") {
                // The new ansible wrapper turned into a folder with an
                // entry: the rename back can't replace it.
                std::fs::remove_file(&ansible).expect("rm");
                std::fs::create_dir(&ansible).expect("dir");
                std::fs::write(ansible.join("inside"), "x").expect("inside");
                return Err(io::Error::from_raw_os_error(28));
            }
            temporary.persist(path).map_err(|err| err.error)
        })
        .expect_err("no space");
        let left = leftovers(&layout);
        assert_eq!(left.len(), 1, "the old copy stays: {left:?}");
        assert_eq!(std::fs::read(&left[0]).expect("copy"), b"old ansible");
        let text = err.to_string();
        let certbot = layout.wrappers.join("certbot");
        assert!(
            text.starts_with(&format!(
                "activate wrapper {}: No space left on device (os error 28); could not put back {}: ",
                certbot.display(),
                ansible.display()
            )),
            "{text}"
        );
        assert!(
            text.ends_with(&format!("; its old copy is kept at {}", left[0].display())),
            "{text}"
        );
    }

    /// A copy commit can't remove is named in the run log (an implicit
    /// drop removes the copies too, but says nothing).
    #[test]
    fn a_copy_commit_cant_remove_is_logged() {
        let (_dir, layout) = tree();
        std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
        let published = publish(&layout, &names(&["ansible"])).expect("published");
        let copies = leftovers(&layout);
        assert_eq!(copies.len(), 1, "{copies:?}");
        std::fs::remove_file(&copies[0]).expect("rm copy");
        let ((), log) = capture(|| published.commit());
        assert!(
            log.contains("could not remove an old wrapper's copy")
                && log.contains(&copies[0].display().to_string()),
            "{log}"
        );
    }

    /// A wrapper path that can't be looked up (a name too long for the
    /// filesystem) stops the set before any rename.
    #[test]
    fn a_wrapper_that_cant_be_looked_up_stops_the_set_before_any_rename() {
        let (_dir, layout) = tree();
        let long = format!("ansible{}", "x".repeat(300));
        let mut renames = 0;
        let err = publish_with(&layout, &names(&["ansible", &long]), |temporary, path| {
            renames += 1;
            temporary.persist(path).map_err(|err| err.error)
        })
        .expect_err("too long");
        assert_eq!(renames, 0);
        assert!(
            matches!(&err, WrapperError::Activate { cause, .. } if cause.raw_os_error() == Some(36)),
            "ENAMETOOLONG: {err:?}"
        );
        assert_eq!(leftovers(&layout), Vec::<PathBuf>::new());
    }

    /// `.sb-wrapper-*` entries a crash left between renames are removed
    /// at the next publish, each logged; nothing else in the folder is.
    #[test]
    fn a_crashs_leftovers_are_swept_at_the_next_publish() {
        let (_dir, layout) = tree();
        let temporary = layout.wrappers.join(".sb-wrapper-AbC123");
        let copy = layout.wrappers.join(".sb-wrapper-xYz789");
        std::fs::write(&temporary, "half a wrapper").expect("temporary");
        std::fs::write(&copy, "old ansible").expect("copy");
        let other = layout.wrappers.join(".sb-other");
        std::fs::write(&other, "mine").expect("other");
        let (written, log) = capture(|| write_all(&layout, &names(&["ansible"])));
        written.expect("written");
        assert_eq!(leftovers(&layout), Vec::<PathBuf>::new());
        assert!(other.exists());
        for path in [&temporary, &copy] {
            assert!(
                log.contains("removed a leftover wrapper file")
                    && log.contains(&path.display().to_string()),
                "{log}"
            );
        }
    }

    #[test]
    fn an_unsafe_name_is_refused() {
        let (_dir, layout) = tree();
        for bad in [
            "../ansible",
            "a/b",
            "ansible\nx",
            "ansible\r",
            "",
            ".",
            "..",
        ] {
            let err = write_all(&layout, &names(&[bad])).expect_err(bad);
            assert_eq!(err.to_string(), format!("unsafe venv command name {bad:?}"));
        }
    }

    /// A name that isn't a venv command's (`ansible*`, `certbot` or
    /// `apprise`, of letters, digits, `.`, `_` and `-`) is refused before
    /// anything is written or removed: the wrapper's `exec` line holds it
    /// unquoted, and the folder holds other programs (sb's, uv's).
    #[test]
    fn a_name_outside_the_venvs_commands_is_refused() {
        let (_dir, layout) = tree();
        let sb = layout.wrappers.join("sb");
        std::fs::write(&sb, HEADER).expect("sb");
        for bad in [
            "ansible;id",
            "ansible$(id)",
            "ansible foo",
            "ansible'x",
            "ansible*",
            "sb",
            "uv",
            "certbot2",
        ] {
            let err = write_all(&layout, &names(&["ansible", bad])).expect_err(bad);
            assert!(
                matches!(&err, WrapperError::UnsafeName(name) if name == bad),
                "{bad}: {err:?}"
            );
            let err = remove_stale(&layout, &names(&[bad]), &[]).expect_err(bad);
            assert!(
                matches!(&err, WrapperError::UnsafeName(name) if name == bad),
                "{bad}: {err:?}"
            );
        }
        assert_eq!(std::fs::read(&sb).expect("sb"), HEADER.as_bytes());
        assert!(!layout.wrappers.join("ansible").exists());
    }

    /// sb-go's `TestStaleWrapperCleanupOnlyUsesPreviousManifest` and
    /// `TestManagedWrapperDetectionRequiresExactHeader`: only a wrapper the
    /// previous manifest listed, the new one doesn't, and that starts with
    /// the exact header goes.
    #[test]
    fn only_managed_stale_wrappers_are_removed() {
        let (_dir, layout) = tree();
        write_all(&layout, &names(&["ansible-current", "ansible-stale"])).expect("written");
        let user_script = layout.wrappers.join("ansible-lint");
        std::fs::write(&user_script, "#!/bin/sh\necho mine\n").expect("user script");
        let binary = layout.wrappers.join("ansible-binary");
        let mut bytes = b"\x7fELF compiled program data: ".to_vec();
        bytes.extend_from_slice(HEADER.as_bytes());
        std::fs::write(&binary, bytes).expect("binary");
        let short = layout.wrappers.join("ansible-short");
        std::fs::write(&short, "#!/bin/sh\n").expect("short");
        let previous = names(&[
            "ansible-current",
            "ansible-stale",
            "ansible-lint",
            "ansible-binary",
            "ansible-short",
            "ansible-absent",
        ]);
        remove_stale(&layout, &previous, &names(&["ansible-current"])).expect("removed");
        assert!(layout.wrappers.join("ansible-current").exists());
        assert!(!layout.wrappers.join("ansible-stale").exists());
        assert!(user_script.exists(), "a user's own script stays");
        assert!(binary.exists());
        assert!(short.exists());
    }

    #[test]
    fn errors_name_the_wrapper() {
        let (dir, layout) = tree();
        std::fs::remove_dir(&layout.wrappers).expect("rm bin");
        let err = write_all(&layout, &names(&["ansible"])).expect_err("no dir");
        let path = layout.wrappers.join("ansible");
        assert!(
            err.to_string()
                .starts_with(&format!("create wrapper for {}: ", path.display())),
            "{err}"
        );
        drop(dir);
    }

    /// The folder's sync after the renames failing (here the folder is
    /// gone by then) is the set's failure, naming the folder, and the set
    /// is put back; what couldn't be is named beside it.
    #[test]
    fn a_folder_that_cant_be_synced_fails_the_set() {
        let (dir, layout) = tree();
        let moved = dir.path().join("moved");
        let result = publish_with(&layout, &names(&["ansible"]), |temporary, path| {
            temporary.persist(path).map_err(|err| err.error)?;
            std::fs::rename(&layout.wrappers, &moved)
        });
        let Err(WrapperError::NotRestored { failed, restore }) = result else {
            panic!("the folder's sync didn't fail the set");
        };
        assert!(
            matches!(&*failed, WrapperError::Activate { path, .. } if *path == layout.wrappers),
            "{failed:?}"
        );
        let wrapper = layout.wrappers.join("ansible");
        assert!(
            restore.contains(&wrapper.display().to_string()),
            "{restore}"
        );
    }

    /// A stale name that is a link (here to itself) isn't sb's wrapper:
    /// it is never opened through, and stays.
    #[test]
    fn a_stale_link_to_itself_stays() {
        let (_dir, layout) = tree();
        let path = layout.wrappers.join("ansible");
        std::os::unix::fs::symlink(&path, &path).expect("a loop");
        remove_stale(&layout, &names(&["ansible"]), &[]).expect("left alone");
        assert!(path.symlink_metadata().is_ok(), "it stays");
    }

    /// A stale name that is a link to a managed wrapper isn't sb's
    /// wrapper and stays, as does the wrapper it names; a FIFO is the
    /// wrapper's read error at once, never waited on, and stays.
    #[test]
    fn a_stale_link_stays_and_a_fifo_is_its_error_without_blocking() {
        let (_dir, layout) = tree();
        write_all(&layout, &names(&["ansible-real"])).expect("written");
        let real = layout.wrappers.join("ansible-real");
        let link = layout.wrappers.join("ansible-link");
        std::os::unix::fs::symlink(&real, &link).expect("link");
        let fifo = layout.wrappers.join("ansible-fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .expect("mkfifo");
        remove_stale(&layout, &names(&["ansible-link"]), &[]).expect("left alone");
        assert!(link.symlink_metadata().is_ok(), "the link stays");
        assert!(real.exists(), "the linked wrapper stays");
        let stale_layout = layout.clone();
        let (sent, received) = std::sync::mpsc::channel();
        let _remover = std::thread::spawn(move || {
            let _ = sent.send(remove_stale(&stale_layout, &names(&["ansible-fifo"]), &[]));
        });
        let removed = received
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the check ended without blocking");
        let err = removed.expect_err("refused");
        assert!(
            matches!(&err, WrapperError::Inspect { path: named, .. } if *named == fifo),
            "{err:?}"
        );
        assert!(
            err.to_string()
                .starts_with(&format!("read wrapper {}: ", fifo.display())),
            "{err}"
        );
        assert!(fifo.symlink_metadata().is_ok(), "the FIFO stays");
    }

    /// A directory where a wrapper goes is never replaced, and isn't read
    /// as a stale wrapper: each is the wrapper's error, naming it; the
    /// directory stays, and no temporary file is left beside it.
    #[test]
    fn a_directory_at_a_wrappers_path_is_its_error() {
        let (dir, layout) = tree();
        let path = layout.wrappers.join("ansible");
        std::fs::create_dir(&path).expect("dir");
        std::fs::write(path.join("inside"), "x").expect("inside");
        let err = write_all(&layout, &names(&["ansible"])).expect_err("a directory");
        assert!(
            err.to_string()
                .starts_with(&format!("activate wrapper {}: ", path.display())),
            "{err}"
        );
        let err = remove_stale(&layout, &names(&["ansible"]), &[]).expect_err("a directory");
        assert!(
            err.to_string()
                .starts_with(&format!("read wrapper {}: ", path.display())),
            "{err}"
        );
        assert!(path.join("inside").exists());
        // The new wrapper's temporary file went with the failure.
        let left: Vec<String> = std::fs::read_dir(&layout.wrappers)
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(".sb-wrapper-"))
            .collect();
        assert_eq!(left, Vec::<String>::new());
        drop(dir);
    }

    /// Unchanged 0755 regular wrappers are skipped without temp files or
    /// renames, while wrong permissions or symlinks are still replaced.
    #[test]
    fn unchanged_wrappers_skip_rewrite_but_wrong_mode_or_symlink_replaces() {
        use std::os::unix::fs::MetadataExt as _;

        let (_dir, layout) = tree();
        let set = names(&["ansible", "certbot"]);
        write_all(&layout, &set).expect("initial");
        let ansible = layout.wrappers.join("ansible");
        let ino = std::fs::symlink_metadata(&ansible).expect("meta").ino();

        let mut renames = 0;
        let published = publish_with(&layout, &set, |temporary, path| {
            renames += 1;
            temporary.persist(path).map_err(|err| err.error)
        })
        .expect("skip unchanged");
        published.commit();
        assert_eq!(renames, 0);
        assert_eq!(
            std::fs::symlink_metadata(&ansible).expect("meta").ino(),
            ino
        );

        // Wrong mode forces a replacement back to 0755.
        std::fs::set_permissions(&ansible, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let published = publish_with(&layout, &set, |temporary, path| {
            renames += 1;
            temporary.persist(path).map_err(|err| err.error)
        })
        .expect("fix mode");
        published.commit();
        assert_eq!(renames, 1);
        assert_eq!(
            std::fs::symlink_metadata(&ansible)
                .expect("meta")
                .permissions()
                .mode()
                & 0o7777,
            0o755
        );

        // A symlink pointing to identical content is replaced with a regular file.
        let target = layout.wrappers.join("target-wrapper");
        std::fs::write(&target, content(&layout, "certbot")).expect("target");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let certbot = layout.wrappers.join("certbot");
        std::fs::remove_file(&certbot).expect("rm");
        std::os::unix::fs::symlink(&target, &certbot).expect("symlink");
        write_all(&layout, &set).expect("replace link");
        assert!(
            std::fs::symlink_metadata(&certbot)
                .expect("meta")
                .file_type()
                .is_file()
        );
    }
}
