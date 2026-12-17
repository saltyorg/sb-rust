//! The run log on the host (spec: startup step 4; capability map,
//! decision 11).
//!
//! Every root run writes a record to `/var/log/sb`: a run span with an id,
//! the command's name, the command's own events, and how the run ended.
//! Argument values are never logged: they can carry secrets
//! (`sb install -e password=...`). tracing-subscriber's fmt layer writes
//! plain text to one file, `sb.log`, never rotated by sb: the file itself
//! is the writer, through tracing-subscriber's `MakeWriter` for `File`,
//! each record one write through `&File`, unbuffered
//! (<https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/fmt/writer/trait.MakeWriter.html>).
//! sb opens it on the log directory's descriptor, `openat` with
//! `O_APPEND|O_CREAT|O_NOFOLLOW|O_NONBLOCK|O_NOCTTY` (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>),
//! after checking and locking down that same descriptor, so a link
//! planted at `sb.log`, or a directory swapped after the check, is never
//! written through; `sb.log` must be a regular file of the user running
//! sb with no other name, so a hard link can't redirect the records. Why not tracing-appender's `RollingFileAppender`,
//! which wrote it before: it opens the file only by path, following any
//! link (ADR-038). An unopenable log is only a warning.
//! Saltbox's logrotate rotates it (maintainer, 2026-10-30): one path to
//! follow, compressed history, managed like Saltbox's other logs. Each run
//! opens the file afresh, so logrotate needs no signal: a run that
//! overlaps a rotation finishes in the renamed file, its record whole (the
//! rule uses `delaycompress`; docs/platform-notes/logrotate.md).

use std::error::Error;
use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;
use rustix::io::Errno;
use tracing::span::EnteredSpan;
use tracing_log::AsLog;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, Targets};

use crate::cancel::Shutdown;

/// The log file's name in the log directory.
const LOG_FILE: &str = "sb.log";

/// The log directory's open: read-only, a directory, closed across exec
/// (`O_NOFOLLOW` added for one that isn't a link).
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// `sb.log`'s open on the directory (`RunLog::open`).
const LOG_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::APPEND)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::CLOEXEC);

/// The level dependencies log at by default (term-ui decision 9), for the
/// tracing filter and the `log` bridge alike (converted with tracing-log's
/// `AsLog`): a `log` record the bridge drops never reaches the filter.
const DEPENDENCY_LEVEL: LevelFilter = LevelFilter::WARN;

/// Where runs log: `SB_LOG_DIR` when set (tests, debugging), otherwise
/// `/var/log/sb`.
pub fn log_dir(override_dir: Option<OsString>) -> PathBuf {
    override_dir.map_or_else(|| PathBuf::from("/var/log/sb"), PathBuf::from)
}

/// What a secret shows as, in place, on screen and in the log (term-ui
/// decision 8, amended: inline masking, in the form Rust's secrecy crate
/// uses, <https://docs.rs/secrecy/0.10.3/secrecy/>).
pub const WITHHELD: &str = "[REDACTED]";

/// A secret value inside a message: its Display and Debug are
/// [`WITHHELD`], so `format!("got {}", Secret::new(&token))` never holds
/// the token, only the placeholder in its place; the rest of the message
/// stays readable. The value is reachable only through
/// [`Secret::expose`]. Why not secrecy's `SecretBox`: it has no `Display`
/// on purpose, and inline masking needs one; it also zeroes the value on
/// drop, which this type doesn't (sb's secrets live in config files and
/// process memory anyway).
#[derive(Clone)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    /// Mark `value` as secret.
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The value, for code that must use it (never to show or log).
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> std::fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(WITHHELD)
    }
}

impl<T> std::fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(WITHHELD)
    }
}

/// An error whose text must not be shown or logged at all (credentials,
/// tokens), for errors whose message sb doesn't write (a library's); when
/// sb writes the message, it marks just the value with [`Secret`].
/// It says nothing of what it holds: its Display and Debug are
/// [`WITHHELD`] and it has no cause, so wherever it sits in a chain, even
/// behind a transparent wrapper or in anyhow's `{:?}`, it and everything
/// below it show and log as the placeholder; what is above it shows as
/// usual. Why not `#[error(transparent)]`: it forwards Display and causes
/// to the secret, and a transparent wrapper around it then skips the
/// marker. The held error is reachable only through [`Sensitive::inner`].
/// It carries text, not control flow: an `Exit` inside it isn't a quiet
/// exit.
pub struct Sensitive(Box<dyn Error + Send + Sync>);

impl Sensitive {
    /// Mark `err` as sensitive.
    pub fn new(err: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self(err.into())
    }

    /// The held error, for code that must act on it (never to show or log).
    #[must_use]
    pub fn inner(&self) -> &(dyn Error + Send + Sync + 'static) {
        self.0.as_ref()
    }
}

impl std::fmt::Display for Sensitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(WITHHELD)
    }
}

impl std::fmt::Debug for Sensitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sensitive({WITHHELD})")
    }
}

impl Error for Sensitive {}

/// One run's log: its id and where it is written.
#[derive(Debug)]
pub struct RunLog {
    id: String,
    /// The file the run writes to.
    file: PathBuf,
    /// The run's span ([`RunLog::enter`], the panic hook).
    span: std::sync::OnceLock<tracing::Span>,
}

impl RunLog {
    /// Open the log in `dir`, creating it root-only (0700), and the
    /// subscriber that writes to it; the caller installs the subscriber.
    /// It also installs the process's `log` logger, tracing-log's bridge,
    /// so dependencies logging through `log` reach that subscriber.
    ///
    /// # Errors
    ///
    /// The I/O error when the directory's name has a `..` in it, the
    /// directory can't be created or read, is a link of another user or
    /// one replaced during the open, belongs to another user, holds files
    /// that aren't sb's logs while its permissions are looser than
    /// root-only, can't be made root-only, or the log file can't be
    /// opened, isn't a regular file, is another user's or has another
    /// name.
    pub fn open(
        dir: &Path,
    ) -> std::io::Result<(Self, impl tracing::Subscriber + Send + Sync + use<>)> {
        // Without a trailing separator, which would make lstat and the
        // `O_NOFOLLOW` open below both follow a link at the last name
        // (path_resolution(7)): `components()` drops it.
        // https://doc.rust-lang.org/std/path/struct.Path.html#method.components
        let dir = &dir.components().collect::<PathBuf>();
        // `components()` keeps a `..`, and the link before it would be
        // followed without the checks below.
        if dir
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(std::io::Error::other(format!(
                "{} names a parent directory (`..`); not logging there",
                dir.display()
            )));
        }
        // Root-only, also when the directory already existed with looser
        // permissions (the files inside follow the umask). An existing
        // directory is only locked down when it holds nothing but sb's logs:
        // a mistaken `SB_LOG_DIR=/tmp` as root must not make /tmp 0700.
        // Created when nothing is there; whatever is there is checked by
        // `open_dir`, a link and a file included. A look that fails for
        // another reason (a file on the way) fails the create the same way.
        if std::fs::symlink_metadata(dir).is_err() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let refused = |why: &str| std::io::Error::other(format!("{} {why}", dir.display()));
        let dir_fd = open_dir(dir).map_err(|why| match why {
            DirRefusal::Rule(why) => refused(why),
            DirRefusal::Io(err) => err,
        })?;
        let meta = rustix::fs::fstat(&dir_fd)?;
        // Only a directory of the user running sb: another user's could hold
        // `sb.log` as a link to a root file.
        if meta.st_uid != crate::root::effective_uid() {
            return Err(refused("belongs to another user; not logging there"));
        }
        if meta.st_mode & 0o7777 != 0o700 {
            if !holds_only_sb_logs(&dir_fd)? {
                return Err(refused(
                    "holds files that aren't sb's logs; not making it root-only",
                ));
            }
            rustix::fs::fchmod(&dir_fd, rustix::fs::Mode::from_raw_mode(0o700))?;
            // Listed again: an entry added between the listing and the
            // lock-down stays, and nothing can be added once it is 0700.
            if !holds_only_sb_logs(&dir_fd)? {
                return Err(refused(
                    "changed while it was made root-only; not logging there",
                ));
            }
        }
        // Appended to (runs that overlap append whole lines), created if
        // missing, never through a link at its name; its mode follows the
        // umask, the directory keeping it private. `O_NONBLOCK` keeps a
        // FIFO at the name from holding the open (it fails with ENXIO
        // without a reader, open(2)); a regular file's writes ignore it.
        let log_fd = rustix::fs::openat(
            &dir_fd,
            LOG_FILE,
            LOG_FLAGS,
            rustix::fs::Mode::from_raw_mode(0o644),
        )
        .map_err(|err| {
            // A link (ELOOP), a FIFO without a reader (ENXIO), or a directory (EISDIR).
            if matches!(err, Errno::LOOP | Errno::NXIO | Errno::ISDIR) {
                refused("has an sb.log that isn't a regular file; not logging there")
            } else {
                err.into()
            }
        })?;
        // A regular file of the user running sb with no other name: a
        // hard link at `sb.log` would hand the run's records to whatever
        // file it names, and another user's file to its owner.
        let log_meta = rustix::fs::fstat(&log_fd)?;
        if rustix::fs::FileType::from_raw_mode(log_meta.st_mode)
            != rustix::fs::FileType::RegularFile
        {
            return Err(refused(
                "has an sb.log that isn't a regular file; not logging there",
            ));
        }
        if log_meta.st_uid != crate::root::effective_uid() {
            return Err(refused("has an sb.log of another user; not logging there"));
        }
        if log_meta.st_nlink != 1 {
            return Err(refused("has an sb.log with other links; not logging there"));
        }
        let writer = std::fs::File::from(log_fd);
        // No colours of fmt's own. Every record goes through `OneLine`, so
        // no value can break it over lines. Child output is sanitized
        // before it is logged (term-ui's runner, `DisplayText` with colour
        // off). A failed write (full disk) isn't reported on stderr, where
        // it would land among the command's own output.
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer)
            .with_ansi(false)
            // Every line names its source, so a dependency's warning says
            // which crate wrote it (maintainer, docker Checkpoint A).
            .with_target(true)
            .log_internal_errors(false)
            .map_event_format(OneLine)
            // fmt's own default is INFO for everything.
            .with_max_level(LevelFilter::TRACE)
            .finish();
        // Verbose by default, no flag (term-ui decision 9): sb's own crates
        // (every target starting with `sb`: sb, sb_cli_core, sb_term_ui,
        // sb_host, sb_docker; a prefix, so a dependency named `sb…` would
        // log at DEBUG too, and none is in the tree) at DEBUG, dependencies
        // at WARN, so the log carries what a debug flag would have without
        // their noise.
        // https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/filter/targets/struct.Targets.html
        let subscriber = Targets::new()
            .with_default(DEPENDENCY_LEVEL)
            .with_target("sb", LevelFilter::DEBUG)
            .with_subscriber(subscriber);
        // Dependencies that log through the `log` crate (bollard) reach the
        // run log through tracing-log's bridge, installed here as the
        // process's `log` logger; only what the filter keeps for
        // dependencies is turned into events (and tracing-subscriber's
        // `tracing-log` feature has fmt write them under their own target,
        // without tracing-log's `log.*` fields). A second install (a second
        // RunLog in one process, as in tests) fails and changes nothing:
        // the bridge forwards to whichever subscriber is current, so the
        // first one serves every RunLog. sb sets no other `log` logger.
        // https://docs.rs/tracing-log/0.2.0/tracing_log/struct.LogTracer.html
        let _ = tracing_log::LogTracer::builder()
            .with_max_level(DEPENDENCY_LEVEL.as_log())
            .init();
        // Only needs to tell runs apart within the log: start time and pid.
        // Why not uuid or fastrand: neither (nor getrandom) is in sb's
        // dependency tree, and the id only has to differ between runs on
        // one host.
        // The nanoseconds' low 64 bits, which move fastest: the wrapping
        // arithmetic keeps only them.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| {
                d.as_secs()
                    .wrapping_mul(1_000_000_000)
                    .wrapping_add(u64::from(d.subsec_nanos()))
            });
        let id = format!("{:016x}", nanos ^ u64::from(std::process::id()));
        let file = dir.join(LOG_FILE);
        Ok((
            Self {
                id,
                file,
                span: std::sync::OnceLock::new(),
            },
            subscriber,
        ))
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The run's span, entered for the whole run: every event in it carries
    /// the run id.
    pub fn enter(&self) -> EnteredSpan {
        self.span().entered()
    }

    /// The run's one span (made on first use, with the run id), so the
    /// panic hook's record and the run's events share it.
    fn span(&self) -> tracing::Span {
        self.span
            .get_or_init(|| tracing::info_span!("run", run = %self.id))
            .clone()
    }

    /// Record panics in the run log (sb-M2): from now on a panic, on any
    /// thread, leaves a record with its message and location in the run's
    /// span (so with the run id, whether or not that thread is in it),
    /// then the hook that was in place before runs (std's: the message on
    /// stderr). Call it once, with the log's subscriber in place; the hook
    /// holds the run's span for the life of the process. The record goes
    /// through the log's formatter, so a message with a newline stays one
    /// record. std's documented way: `take_hook` the previous hook,
    /// `set_hook` one that calls it
    /// (<https://doc.rust-lang.org/std/panic/fn.take_hook.html>,
    /// <https://doc.rust-lang.org/std/panic/struct.PanicHookInfo.html>).
    /// Known limit: a panic inside the log's own writing (the formatter
    /// holding the file) can't be recorded there.
    pub fn record_panics(&self) {
        let run = self.span();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // A payload that isn't text reads as std's own hook writes it.
            let message = info.payload_as_str().unwrap_or("Box<dyn Any>");
            let location = info
                .location()
                .map_or_else(|| "unknown".to_string(), ToString::to_string);
            run.in_scope(|| tracing::error!(location, "panicked: {message}"));
            previous(info);
        }));
    }

    /// The run record: sb's version (the binary's build info, not this
    /// library's package version) and the command's name, never its
    /// arguments.
    pub fn started(&self, command: &str, version: &str) {
        tracing::info!(version, command, "run started");
    }

    /// How the run ended (see [`outcome`]). A failure's error goes in as
    /// tracing's error field, which prints its causes too
    /// (`error=... error.sources=[...]`); a [`Sensitive`] error in the chain
    /// writes only the placeholder, as its Display is that and it has no
    /// cause.
    pub fn finished(&self, outcome: &str, error: Option<&(dyn Error + 'static)>) {
        // A quiet exit is the outcome (`exit 7`, `interrupted (exit 130)`),
        // not an error: logging it beside would read `error=exit code 1`.
        // Accepted (Task 8a review): a context wrapped around the exit, or
        // "broken pipe" for a quiet 141, isn't recorded either; what went
        // wrong before a quiet exit is logged where it happened (a step).
        let error = error.filter(|err| crate::exit::quiet_exit(*err).is_none());
        if let Some(error) = error {
            tracing::info!(outcome, error, "run finished");
        } else {
            tracing::info!(outcome, "run finished");
        }
    }

    /// Where to look, for the error block's `details:` line.
    #[must_use]
    pub fn pointer(&self) -> String {
        format!("{} (run {})", self.file.display(), self.id)
    }
}

/// The run log's event formatter: fmt's own [`Format`] (the builder's,
/// configured above: its layout, `key=value` fields, `error.sources`, the
/// bare message, tracing-log's `log.*` fields left out) writes the record
/// into a buffer, and the record goes to the file through [`Escaping`],
/// its final newline kept. So every record (its message, an error and its
/// causes, Debug and Display fields, span fields, those recorded later,
/// and records bridged from `log`, their target included, which fmt
/// writes outside the field formatter) is always one line (san-M2). The
/// one choke point, tracing-subscriber's documented hook for how a whole
/// event is written
/// (<https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/fmt/trait.FormatEvent.html>,
/// set with
/// <https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/fmt/struct.SubscriberBuilder.html#method.map_event_format>).
/// The guarantee is one line per record, not per field: a value can
/// append text that looks like a field inside its own record (the first
/// occurrence of a key is the real one).
///
/// Why not fmt's own escaping: since 0.3.20 it escapes ESC, BEL, BS, FF,
/// DEL and C1 in messages and errors only (as `\x1b`, kept as it is),
/// never `\n` or `\r`, and nothing in a `%` field. Why not `fmt().json()`:
/// it escapes everything but changes the log's format (cli-core spec,
/// step 4) and adds the `json` feature. Why not `debug_fn` as the field
/// formatter: its visitor gets an error as its Display only, losing
/// `error.sources`, and a target isn't a field.
///
/// [`Format`]: tracing_subscriber::fmt::format::Format
struct OneLine<E>(E);

impl<S, N, E> tracing_subscriber::fmt::FormatEvent<S, N> for OneLine<E>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    N: for<'a> tracing_subscriber::fmt::FormatFields<'a> + 'static,
    E: tracing_subscriber::fmt::FormatEvent<S, N>,
{
    fn format_event(
        &self,
        ctx: &tracing_subscriber::fmt::FmtContext<'_, S, N>,
        mut writer: tracing_subscriber::fmt::format::Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> std::fmt::Result {
        let mut record = String::new();
        self.0.format_event(
            ctx,
            tracing_subscriber::fmt::format::Writer::new(&mut record),
            event,
        )?;
        let line = record.strip_suffix('\n').unwrap_or(&record);
        std::fmt::Write::write_str(&mut Escaping(&mut writer), line)?;
        std::fmt::Write::write_char(&mut writer, '\n')
    }
}

/// A writer that escapes control characters (`\n`, `\r`, `\t`, `\u{1b}`)
/// and the line and paragraph separators U+2028 and U+2029, which split
/// lines in some tools, in std's `char::escape_debug` forms
/// (<https://doc.rust-lang.org/std/primitive.char.html#method.escape_debug>),
/// and passes everything else through, fmt's escapes (`\x1b`) included.
/// Bidi and zero-width marks pass as they are, as in table cells (the
/// plan's decision 19): they can't end a record.
struct Escaping<W>(W);

impl<W: std::fmt::Write> std::fmt::Write for Escaping<W> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        if text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            return self.0.write_str(text);
        }
        let mut rest = 0;
        let ends_a_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        for (at, c) in text.char_indices().filter(|&(_, c)| ends_a_line(c)) {
            self.0.write_str(&text[rest..at])?;
            write!(self.0, "{}", c.escape_debug())?;
            rest = at + c.len_utf8();
        }
        self.0.write_str(&text[rest..])
    }
}

/// Whether every entry in `dir` is one of sb's log files: a regular file
/// (`file_type` doesn't follow symlinks) named `sb.log` or one of
/// logrotate's names for its rotated copies (`sb.log.1`, `sb.log.2.gz`,
/// `sb.log-20261030` with `dateext`; not `extension`, other `dateformat`s
/// or `olddir`: docs/platform-notes/logrotate.md). An empty directory
/// counts as sb's.
fn holds_only_sb_logs(dir: &OwnedFd) -> std::io::Result<bool> {
    // Listed through the checked descriptor (rustix's `Dir::read_from`
    // reopens it as `.`,
    // <https://docs.rs/rustix/1.1.6/rustix/fs/struct.Dir.html#method.read_from>),
    // never by path again.
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy();
        if name == "." || name == ".." {
            continue;
        }
        let is_sb_log = name
            .strip_prefix(LOG_FILE)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-']));
        if !is_sb_log {
            return Ok(false);
        }
        // Its type and owner, without following a link: only a regular
        // file of the user running sb is one of sb's logs.
        let meta = rustix::fs::statat(
            dir,
            entry.file_name(),
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )?;
        if rustix::fs::FileType::from_raw_mode(meta.st_mode) != rustix::fs::FileType::RegularFile
            || meta.st_uid != crate::root::effective_uid()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Why the log directory couldn't be opened: a rule's refusal, or the
/// system's error.
enum DirRefusal {
    Rule(&'static str),
    Io(std::io::Error),
}

/// `dir` opened as a directory: a link only when the user running sb owns
/// the link itself (root's `/var/log/sb` pointing at another disk), then
/// followed; a directory without following a link put there since; else
/// refused.
fn open_dir(dir: &Path) -> Result<OwnedFd, DirRefusal> {
    open_dir_between(dir, || {})
}

/// [`open_dir`], with `between` run after the first look at `dir` and
/// before its open (a test's swap of the link).
fn open_dir_between(dir: &Path, between: impl FnOnce()) -> Result<OwnedFd, DirRefusal> {
    let meta = std::fs::symlink_metadata(dir).map_err(DirRefusal::Io)?;
    let flags = if meta.file_type().is_symlink() {
        if meta.uid() != crate::root::effective_uid() {
            return Err(DirRefusal::Rule(
                "is a link of another user; not logging there",
            ));
        }
        DIR_FLAGS
    } else if meta.is_dir() {
        DIR_FLAGS.union(OFlags::NOFOLLOW)
    } else {
        return Err(DirRefusal::Rule("isn't a directory; not logging there"));
    };
    between();
    let opened = rustix::fs::open(dir, flags, rustix::fs::Mode::empty())
        .map_err(|err| DirRefusal::Io(err.into()))?;
    // A link is looked at again: one renamed away and replaced between
    // the look and the open (`/var/log` is group-writable without the
    // sticky bit) is a different link, or no longer the user's own.
    if meta.file_type().is_symlink() {
        let again = std::fs::symlink_metadata(dir).map_err(DirRefusal::Io)?;
        if (again.dev(), again.ino()) != (meta.dev(), meta.ino())
            || again.uid() != crate::root::effective_uid()
        {
            return Err(DirRefusal::Rule(
                "changed while it was opened; not logging there",
            ));
        }
    }
    Ok(opened)
}

/// How a run ended, for its last log line: a signal, a requested or quiet
/// exit code (classified as [`crate::exit::report`] does), a failure, or
/// done.
#[must_use]
pub fn outcome(shutdown: &Shutdown, error: Option<&(dyn Error + 'static)>) -> String {
    match (shutdown.requested(), error) {
        (Some(code), _) if shutdown.interrupted() => format!("interrupted (exit {code})"),
        (Some(code), _) => format!("exit {code}"),
        (None, Some(err)) => match crate::exit::quiet_exit(err) {
            Some(code) => format!("exit {code}"),
            None => "failed".to_string(),
        },
        (None, None) => "done".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The one log file a test run wrote.
    fn log_text(dir: &Path) -> String {
        let files: Vec<_> = std::fs::read_dir(dir)
            .expect("log dir")
            .map(|e| e.expect("entry").path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0]
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        assert!(
            name.starts_with("sb.") && Path::new(&name).extension().is_some_and(|e| e == "log"),
            "{name}"
        );
        std::fs::read_to_string(&files[0]).expect("read log")
    }

    #[test]
    fn a_run_records_its_command_events_and_outcome() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.started("version", "3.1.4");
            tracing::info!("\x1b[32mGet: jq\x1b[0m");
            log.finished("done", None);
        });
        let text = log_text(dir.path());
        assert!(text.contains(&format!("run{{run={}}}", log.id())), "{text}");
        assert!(
            text.contains("run started") && text.contains("command=\"version\""),
            "{text}"
        );
        assert!(
            text.contains("version=\"3.1.4\""),
            "sb's version, not the library's: {text}"
        );
        assert!(
            text.contains("run finished") && text.contains("outcome=\"done\""),
            "{text}"
        );
        assert!(text.contains("Get: jq"), "{text}");
        assert!(!text.contains('\x1b'), "escape codes in the log: {text:?}");
    }

    /// A forged record: a newline, then what a "run finished" line looks
    /// like, and a carriage return.
    const FORGED: &str =
        "boom\n2026-11-12T00:00:00.000000Z  INFO run{run=0}: sb: run finished outcome=\"done\"\r";

    /// The forged text through a Debug that writes it raw (std's Debug for
    /// `str` would escape it itself).
    struct RawDebug;

    impl std::fmt::Debug for RawDebug {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(FORGED)
        }
    }

    /// An error whose message and cause hold the forged text.
    #[derive(Debug)]
    struct Forged(Option<Box<Forged>>);

    impl std::fmt::Display for Forged {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(FORGED)
        }
    }

    impl Error for Forged {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            self.0.as_deref().map(|e| e as &(dyn Error + 'static))
        }
    }

    /// No logged value can forge a record (san-M2, cli-M3, docker-L1): a
    /// newline and a "run finished" line through the message, an error
    /// and its cause, a Debug field, a Display field (`%`, as docker's
    /// `error = %cause`), a span field, one recorded later, a record
    /// bridged from `log` and one whose target is built from data each
    /// stay in one record, escaped.
    #[test]
    fn no_logged_value_can_forge_a_record() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        let error = Forged(Some(Box::new(Forged(None))));
        let target = format!("dependency {FORGED}");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            tracing::info!("message {FORGED}");
            tracing::info!(error = &error as &(dyn Error + 'static), "error");
            tracing::info!(value = ?RawDebug, "debug");
            tracing::info!(value = %FORGED, "display");
            tracing::info_span!("step", label = %FORGED).in_scope(|| tracing::info!("span"));
            let span = tracing::info_span!("later", label = tracing::field::Empty);
            span.record("label", tracing::field::display(FORGED));
            span.in_scope(|| tracing::info!("recorded"));
            tracing_log::log::warn!(target: "dependency", "bridged {FORGED}");
            tracing_log::log::warn!(target: &target, "dynamic");
        });
        let text = log_text(dir.path());
        let records: Vec<_> = text.lines().collect();
        assert_eq!(records.len(), 8, "{text}");
        assert!(!text.contains('\r'), "{text:?}");
        let escaped = r#"boom\n2026-11-12T00:00:00.000000Z  INFO run{run=0}: sb: run finished outcome="done"\r"#;
        for (record, kind) in records.iter().zip([
            "message", "error", "debug", "display", "span", "recorded", "bridged", "dynamic",
        ]) {
            assert!(record.contains(kind), "{kind}: {record}");
            assert!(record.contains(escaped), "{kind}: {record}");
        }
        // The error's cause too.
        assert!(records[1].contains("error.sources=["), "{}", records[1]);
        assert_eq!(
            records[1].matches("run finished").count(),
            2,
            "{}",
            records[1]
        );
    }

    /// The line and paragraph separators, which split lines in some tools,
    /// are escaped too; an ESC is written once in fmt's own `\x1b` form in
    /// a message, and escaped in a `%` field, where fmt leaves it.
    #[test]
    fn separators_and_escapes_stay_in_the_record() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            tracing::info!("separators a\u{2028}b\u{2029}c");
            tracing::info!("esc \x1b[31mred");
            tracing::info!(value = %"x\x1b[2Jy", "esc display");
        });
        let text = log_text(dir.path());
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(!text.contains(['\u{2028}', '\u{2029}', '\x1b']), "{text:?}");
        assert!(text.contains(r"separators a\u{2028}b\u{2029}c"), "{text}");
        assert!(text.contains(r"esc \x1b[31mred"), "{text}");
        assert!(text.contains(r"value=x\u{1b}[2Jy"), "{text}");
    }

    /// The directory is root-only (decision 11): 0700.
    #[test]
    fn the_log_directory_is_private() {
        let parent = tempfile::tempdir().expect("temp dir");
        let dir = parent.path().join("sb");
        let _ = RunLog::open(&dir).expect("open");
        let mode = std::fs::metadata(&dir).expect("dir").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// An existing directory made with looser permissions becomes 0700 too:
    /// the files inside follow the umask (typically 0644).
    #[test]
    fn an_existing_open_directory_is_made_private() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let _ = RunLog::open(dir.path()).expect("open");
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// The case the check exists for: an existing, too-open `/var/log/sb`
    /// that already holds sb's logs is made private and used.
    #[test]
    fn an_open_directory_of_sb_logs_is_made_private() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("sb.log.1"), "old run\n").expect("write");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        RunLog::open(dir.path()).expect("the run log opens");
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// An existing directory holding anything but sb's logs isn't sb's to
    /// lock down (a mistaken `SB_LOG_DIR=/tmp` as root): `open` refuses it
    /// and leaves its permissions alone.
    #[test]
    fn a_directory_with_other_files_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        std::fs::write(dir.path().join("someone-elses.txt"), "x").expect("write");
        std::assert_matches!(RunLog::open(dir.path()).map(|(log, _)| log), Err(_));
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
    }

    /// A directory that can't be made fails `open`; the caller warns and
    /// runs on without a log.
    #[test]
    fn an_unusable_directory_fails_to_open() {
        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::assert_matches!(
            RunLog::open(&file.path().join("sb")).map(|(log, _)| log),
            Err(_)
        );
    }

    /// The pointer names the file the run writes, and the run.
    #[test]
    fn the_pointer_names_the_file_and_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.started("version", "0.1.0");
        });
        // The one file in the directory is the one the run wrote.
        let written: Vec<_> = std::fs::read_dir(dir.path())
            .expect("dir")
            .map(|e| e.expect("entry").path())
            .collect();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(
            log.pointer(),
            format!("{} (run {})", written[0].display(), log.id())
        );
    }

    /// An already-private directory is used as it is, other files and all
    /// (`SB_LOG_DIR` pointing somewhere root-only); nothing is changed.
    #[test]
    fn an_already_private_directory_is_used_as_is() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        std::fs::write(dir.path().join("someone-elses.txt"), "x").expect("write");
        RunLog::open(dir.path()).expect("the run log opens");
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("someone-elses.txt")).expect("still there"),
            "x"
        );
    }

    /// `RunLog::open` refuses `dir` with `rule`'s message after the
    /// directory's name: not by another rule, and not by a failure of the
    /// system's.
    #[track_caller]
    fn assert_refused(dir: &Path, rule: &str) {
        let Err(err) = RunLog::open(dir) else {
            panic!("{} opened as a log directory", dir.display());
        };
        assert_eq!(err.kind(), std::io::ErrorKind::Other, "{err}");
        assert_eq!(err.to_string(), format!("{} {rule}", dir.display()));
    }

    /// A symlink (or directory) named like a log isn't one of sb's logs:
    /// only regular files with sb's log names count.
    #[test]
    fn a_link_named_like_a_log_is_not_sbs() {
        let dir = tempfile::tempdir().expect("temp dir");
        let elsewhere = tempfile::NamedTempFile::new().expect("temp file");
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("sb.log")).expect("symlink");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        assert_refused(
            dir.path(),
            "holds files that aren't sb's logs; not making it root-only",
        );
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
    }

    /// A directory owned by another user isn't trusted, private or not: its
    /// owner could plant `sb.log` as a link to a root file for a
    /// root run to append to. Making one needs root (`SB_TEST_ROOT=1`).
    #[test]
    fn another_users_directory_is_refused() {
        if !crate::testing::root_tests() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        std::os::unix::fs::chown(dir.path(), Some(65534), Some(65534)).expect("chown");
        assert_refused(dir.path(), "belongs to another user; not logging there");
    }

    /// A link at the log directory, made by the user running sb (root's
    /// `/var/log/sb` pointing at another disk), is followed: its target
    /// is made root-only and the log is written there.
    #[test]
    fn a_link_of_the_runs_own_user_is_followed_and_its_target_made_private() {
        let parent = tempfile::tempdir().expect("temp dir");
        let target = parent.path().join("elsewhere");
        std::fs::create_dir(&target).expect("target");
        std::fs::write(target.join("sb.log.1"), "old run\n").expect("write");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let link = parent.path().join("sb");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let (log, subscriber) = RunLog::open(&link).expect("open");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.started("version", "0.1.0");
        });
        let mode = std::fs::metadata(&target)
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        let written = std::fs::read_to_string(target.join("sb.log")).expect("the log");
        assert!(written.contains(log.id()), "{written}");
    }

    /// A link at the log directory owned by another user isn't trusted,
    /// whoever owns its target: it is refused, and the target's mode is
    /// left as it was. Making one needs root (`SB_TEST_ROOT=1`).
    #[test]
    fn another_users_link_is_refused_and_its_target_left_alone() {
        if !crate::testing::root_tests() {
            return;
        }
        let parent = tempfile::tempdir().expect("temp dir");
        let target = parent.path().join("elsewhere");
        std::fs::create_dir(&target).expect("target");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let link = parent.path().join("sb");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
        assert_refused(&link, "is a link of another user; not logging there");
        let mode = std::fs::metadata(&target)
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!target.join("sb.log").exists());
    }

    /// A trailing separator doesn't make the link at the directory's name
    /// followed unchecked (lstat and `O_NOFOLLOW` both follow the last
    /// link of `link/`): another user's is refused there too.
    #[test]
    fn another_users_link_with_a_trailing_separator_is_refused() {
        if !crate::testing::root_tests() {
            return;
        }
        let parent = tempfile::tempdir().expect("temp dir");
        let target = parent.path().join("elsewhere");
        std::fs::create_dir(&target).expect("target");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let link = parent.path().join("sb");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
        let given = PathBuf::from(format!("{}/", link.display()));
        let Err(err) = RunLog::open(&given) else {
            panic!("{} opened as a log directory", given.display());
        };
        assert_eq!(
            err.to_string(),
            format!(
                "{} is a link of another user; not logging there",
                link.display()
            )
        );
        let mode = std::fs::metadata(&target)
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!target.join("sb.log").exists());
    }

    /// The rule `dir`'s open was refused by, if it was.
    fn refusal(opened: &Result<OwnedFd, DirRefusal>) -> Option<&'static str> {
        match opened {
            Err(DirRefusal::Rule(why)) => Some(*why),
            _ => None,
        }
    }

    /// The link at the directory's name renamed away and replaced by
    /// another of the same user between the look and the open is refused,
    /// not followed.
    #[test]
    fn a_link_swapped_before_the_open_is_refused() {
        let parent = tempfile::tempdir().expect("temp dir");
        for target in ["first", "second"] {
            std::fs::create_dir(parent.path().join(target)).expect("target");
        }
        let link = parent.path().join("sb");
        std::os::unix::fs::symlink(parent.path().join("first"), &link).expect("symlink");
        // Renamed away, as a writer of the parent could, then replaced.
        let opened = open_dir_between(&link, || {
            std::fs::rename(&link, parent.path().join("moved")).expect("rename");
            std::os::unix::fs::symlink(parent.path().join("second"), &link).expect("symlink");
        });
        assert_eq!(
            refusal(&opened),
            Some("changed while it was opened; not logging there")
        );
    }

    /// Root's link swapped for another user's between the look and the
    /// open is refused (`SB_TEST_ROOT=1`).
    #[test]
    fn a_link_handed_to_another_user_before_the_open_is_refused() {
        if !crate::testing::root_tests() {
            return;
        }
        let parent = tempfile::tempdir().expect("temp dir");
        let target = parent.path().join("elsewhere");
        std::fs::create_dir(&target).expect("target");
        let link = parent.path().join("sb");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let opened = open_dir_between(&link, || {
            std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
        });
        assert_eq!(
            refusal(&opened),
            Some("changed while it was opened; not logging there")
        );
    }

    /// An `sb.log` hard-linked to another user's file is refused, and the
    /// file isn't written (`SB_TEST_ROOT=1`).
    #[test]
    fn a_hard_link_to_another_users_file_is_refused_and_not_written() {
        if !crate::testing::root_tests() {
            return;
        }
        let parent = tempfile::tempdir().expect("temp dir");
        let dir = parent.path().join("logs");
        std::fs::create_dir(&dir).expect("dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let theirs = parent.path().join("theirs");
        std::fs::write(&theirs, "someone else's\n").expect("write");
        std::os::unix::fs::chown(&theirs, Some(65534), Some(65534)).expect("chown");
        std::fs::hard_link(&theirs, dir.join("sb.log")).expect("hard link");
        assert_refused(&dir, "has an sb.log of another user; not logging there");
        assert_eq!(
            std::fs::read_to_string(&theirs).expect("read"),
            "someone else's\n"
        );
        // Another user's file at the name, not linked, the same.
        std::fs::remove_file(dir.join("sb.log")).expect("unlink");
        std::fs::rename(&theirs, dir.join("sb.log")).expect("rename");
        assert_refused(&dir, "has an sb.log of another user; not logging there");
    }

    /// An `sb.log` with a second name is refused: the other name could be
    /// anywhere on the file system.
    #[test]
    fn an_sb_log_with_other_links_is_refused() {
        let parent = tempfile::tempdir().expect("temp dir");
        let dir = parent.path().join("logs");
        std::fs::create_dir(&dir).expect("dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let other = parent.path().join("other");
        std::fs::write(&other, "kept\n").expect("write");
        std::fs::hard_link(&other, dir.join("sb.log")).expect("hard link");
        assert_refused(&dir, "has an sb.log with other links; not logging there");
        assert_eq!(std::fs::read_to_string(&other).expect("read"), "kept\n");
    }

    /// A rotated log of another user isn't one of sb's: the directory is
    /// neither used nor made root-only (`SB_TEST_ROOT=1`).
    #[test]
    fn another_users_rotated_log_keeps_the_directory_as_it_is() {
        if !crate::testing::root_tests() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let rotated = dir.path().join("sb.log.1");
        std::fs::write(&rotated, "old\n").expect("write");
        std::os::unix::fs::chown(&rotated, Some(65534), Some(65534)).expect("chown");
        assert_refused(
            dir.path(),
            "holds files that aren't sb's logs; not making it root-only",
        );
        let mode = std::fs::metadata(dir.path())
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
    }

    /// A `..` in the directory's name is refused before anything is
    /// looked at or made: the link before it would be followed unchecked.
    #[test]
    fn a_parent_component_is_refused() {
        let parent = tempfile::tempdir().expect("temp dir");
        let given = parent.path().join("a").join("..").join("b");
        let Err(err) = RunLog::open(&given) else {
            panic!("{} opened as a log directory", given.display());
        };
        assert_eq!(
            err.to_string(),
            format!(
                "{} names a parent directory (`..`); not logging there",
                given.display()
            )
        );
        assert!(!parent.path().join("a").exists());
        assert!(!parent.path().join("b").exists());
    }

    /// An `sb.log` that is a link to another file is refused, in a
    /// private directory too, and nothing is written through it.
    #[test]
    fn a_log_file_that_is_a_link_is_refused_and_not_written() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        let other = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(other.path(), "someone else's\n").expect("write");
        std::os::unix::fs::symlink(other.path(), dir.path().join("sb.log")).expect("symlink");
        let opened = RunLog::open(dir.path());
        if let Ok((log, subscriber)) = opened {
            tracing::subscriber::with_default(subscriber, || {
                let _run = log.enter();
                log.started("version", "0.1.0");
            });
            panic!("a linked sb.log opened");
        }
        assert_refused(
            dir.path(),
            "has an sb.log that isn't a regular file; not logging there",
        );
        assert_eq!(
            std::fs::read_to_string(other.path()).expect("read"),
            "someone else's\n"
        );
    }

    /// An `sb.log` that isn't a regular file is refused, a FIFO without
    /// blocking the open and one with a reader by its type.
    #[test]
    fn a_log_file_that_isnt_a_regular_file_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        let fifo = dir.path().join("sb.log");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .expect("fifo");
        assert_refused(
            dir.path(),
            "has an sb.log that isn't a regular file; not logging there",
        );
        let _reader = rustix::fs::open(
            &fifo,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .expect("reader");
        assert_refused(
            dir.path(),
            "has an sb.log that isn't a regular file; not logging there",
        );
    }

    /// A directory at `sb.log` gets the same non-regular-file refusal.
    #[test]
    fn a_directory_at_sb_log_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        std::fs::create_dir(dir.path().join("sb.log")).expect("mkdir");
        assert_refused(
            dir.path(),
            "has an sb.log that isn't a regular file; not logging there",
        );
    }

    /// Special mode bits (such as setgid on a 0o2700 directory) are cleared
    /// to plain 0o700, checking that only sb's logs are inside first.
    #[test]
    fn special_mode_bits_on_the_directory_are_cleared() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o2700))
            .expect("chmod");
        let _run = RunLog::open(dir.path()).expect("opens");
        let mode = std::fs::metadata(dir.path()).expect("stat").mode() & 0o7777;
        assert_eq!(mode, 0o700);
    }

    /// A file where the directory should be is refused by name.
    #[test]
    fn a_file_at_the_directorys_name_is_refused() {
        let file = tempfile::NamedTempFile::new().expect("temp file");
        assert_refused(file.path(), "isn't a directory; not logging there");
    }

    /// Only sb's log names count: another program's `.log` makes
    /// the directory someone else's.
    #[test]
    fn another_programs_log_is_not_sbs() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        std::fs::write(dir.path().join("notes.log"), "x").expect("write");
        assert_refused(
            dir.path(),
            "holds files that aren't sb's logs; not making it root-only",
        );
    }

    /// One file, `sb.log`, whatever the date: Saltbox's logrotate rotates
    /// it.
    #[test]
    fn runs_write_to_sb_log() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.started("version", "0.1.0");
        });
        assert!(dir.path().join("sb.log").is_file());
        assert!(
            log.pointer()
                .starts_with(&format!("{} ", dir.path().join("sb.log").display()))
        );
    }

    /// logrotate's names for rotated copies (numbered, dated with
    /// `dateext`, compressed) are sb's logs too, so a too-open directory
    /// holding them is still made private.
    #[test]
    fn rotated_logs_are_sbs() {
        let dir = tempfile::tempdir().expect("temp dir");
        for name in [
            "sb.log",
            "sb.log.1",
            "sb.log.2.gz",
            "sb.log-20261030",
            "sb.log-20261029.gz",
        ] {
            std::fs::write(dir.path().join(name), "old run\n").expect("write");
        }
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        RunLog::open(dir.path()).expect("the run log opens");
    }

    /// A name that only starts like sb's log isn't one.
    #[test]
    fn a_name_like_sb_log_is_not_sbs() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("sb.logger"), "x").expect("write");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        std::assert_matches!(RunLog::open(dir.path()).map(|(log, _)| log), Err(_));
    }

    #[test]
    fn the_directory_defaults_to_var_log_sb() {
        assert_eq!(log_dir(None), PathBuf::from("/var/log/sb"));
        assert_eq!(log_dir(Some("/tmp/x".into())), PathBuf::from("/tmp/x"));
    }

    /// The outcome word says how the run ended; a failure's error and its
    /// causes go in as a field (see `finished`).
    #[test]
    fn outcomes_name_how_the_run_ended() {
        let shutdown = Shutdown::new();
        assert_eq!(outcome(&shutdown, None), "done");
        let err = std::io::Error::other("disk full");
        assert_eq!(outcome(&shutdown, Some(&err)), "failed");
        let pipe = crate::exit::output_error(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        assert_eq!(outcome(&shutdown, Some(&pipe)), "exit 141");
        assert_eq!(outcome(&shutdown, Some(&crate::exit::Exit(5))), "exit 5");
        let interrupted = Shutdown::new();
        interrupted.signalled(signal_hook::consts::SIGTERM);
        assert_eq!(outcome(&interrupted, Some(&err)), "interrupted (exit 143)");
        let requested = Shutdown::new();
        let _ = requested.request(4);
        assert_eq!(outcome(&requested, None), "exit 4");
    }

    /// A quiet exit (a requested code, the runner's `Exit(1)` after an
    /// interruption, a broken pipe) is the outcome, not an error: the run
    /// record doesn't repeat it as `error=exit code 1` (config Task 12's
    /// review, carried to exec Task 8a).
    #[test]
    fn a_quiet_exit_is_not_logged_as_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        let quiet = crate::exit::Exit(1);
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.finished("interrupted (exit 130)", Some(&quiet));
        });
        let text = log_text(dir.path());
        let record = text
            .lines()
            .find(|l| l.contains("run finished"))
            .expect("record");
        assert!(
            record.contains(r#"outcome="interrupted (exit 130)""#),
            "{record}"
        );
        assert!(!record.contains("error"), "{record}");
    }

    /// A failure's error and causes reach the log through tracing's error
    /// field (`error=... error.sources=[...]`).
    #[test]
    fn a_failure_logs_its_error_and_causes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        let err = crate::root::RelaunchError::Exec(std::io::Error::other("no sudo"));
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.finished("failed", Some(&err));
        });
        let text = log_text(dir.path());
        assert!(text.contains("outcome=\"failed\""), "{text}");
        assert!(
            text.contains("error=could not relaunch as root through sudo"),
            "{text}"
        );
        assert!(text.contains("error.sources=[no sudo]"), "{text}");
    }

    /// An error marked sensitive never reaches the log: the record says it
    /// was withheld (term-ui decision 8; CONSTRAINTS.md, logging).
    #[test]
    fn a_sensitive_error_is_withheld_from_the_log() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        let secret = std::io::Error::other("secret hunter2-not-real");
        let err = Sensitive::new(secret);
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.finished("failed", Some(&err));
        });
        let text = log_text(dir.path());
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains(WITHHELD), "{text}");
        assert!(text.contains("outcome=\"failed\""), "{text}");
    }

    /// The held error stays reachable for code that acts on it, while the
    /// marker itself prints only the placeholder.
    #[test]
    fn a_sensitive_error_keeps_its_inner_error() {
        let err = Sensitive::new(std::io::Error::other("secret hunter2-not-real"));
        assert_eq!(err.inner().to_string(), "secret hunter2-not-real");
        assert_eq!(err.to_string(), WITHHELD);
        assert_eq!(format!("{err:?}"), format!("Sensitive({WITHHELD})"));
    }

    /// An outer error with a sensitive cause logs the outer part and the
    /// placeholder.
    #[test]
    fn a_sensitive_cause_is_withheld_from_the_log() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (log, subscriber) = RunLog::open(dir.path()).expect("open");
        let secret = Sensitive::new(std::io::Error::other("secret hunter2-not-real"));
        let err = Outer(secret);
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.finished("failed", Some(&err));
        });
        let text = log_text(dir.path());
        assert!(!text.contains("hunter2"), "{text}");
        assert!(
            text.contains("error=check failed error.sources=[[REDACTED]]"),
            "{text}"
        );
    }

    /// An error with one cause, for the test above.
    #[derive(Debug, thiserror::Error)]
    #[error("check failed")]
    struct Outer(#[source] Sensitive);
}
