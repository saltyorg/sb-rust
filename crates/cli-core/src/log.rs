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
mod tests;
