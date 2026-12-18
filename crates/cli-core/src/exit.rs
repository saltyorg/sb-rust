//! Exit codes and the error block (spec: "Exit codes", "Errors").
//!
//! Commands return any `std::error::Error`; the binary uses anyhow, whose
//! errors expose their causes through `source()` like any other. Parse
//! errors never reach here: clap prints them and exits 2 itself.

use std::error::Error;
use std::fmt::Write as _;
use std::io::Write;
pub use std::process::ExitCode;
use std::process::Termination;

use crate::cancel::{self, Shutdown};
use crate::theme::{self, Role, Theme};

mod reader_gone;
pub use reader_gone::ReaderGone;

/// End the run with this exit code and print nothing more: a wrapped
/// child's own code, or an error the command has already shown.
#[derive(Debug, thiserror::Error)]
#[error("exit code {0}")]
pub struct Exit(pub u8);

/// How a run ends: with an exit code, or by the signal that interrupted
/// it, its default action re-raised so a parent sees sb was killed by it
/// (exec decision 7, "wait and cooperative exit"). sb's `main` returns
/// it, std's documented way for `main` to choose how the process ends
/// (<https://doc.rust-lang.org/std/process/trait.Termination.html>). std
/// calls [`Termination::report`] after `main`'s locals are dropped, so the
/// run log and the terminal are already put back when the signal ends the
/// process, and flushes stdout only after it returns (UNVERIFIED: no
/// documented guarantee; checked against std's `rt::lang_start_internal`
/// and `rt::cleanup` in Rust 1.99.1 and 1.100.0, and pinned by cli-core's
/// `a_finished_interrupted_run_ends_by_its_signal`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[must_use = "the run ends as this says only when main returns it"]
pub enum RunEnd {
    Code(ExitCode),
    Signal(i32),
}

impl RunEnd {
    /// Whether the run ends by SIGINT (Ctrl-C), after which an
    /// interactive shell prints a newline of its own (the blank line at
    /// the end, [`crate::tail::finish`]).
    #[must_use]
    pub fn by_sigint(self) -> bool {
        self == Self::Signal(signal_hook::consts::SIGINT)
    }
}

impl From<ExitCode> for RunEnd {
    fn from(code: ExitCode) -> Self {
        Self::Code(code)
    }
}

impl Termination for RunEnd {
    fn report(self) -> ExitCode {
        match self {
            Self::Code(code) => code,
            Self::Signal(signal) => {
                // std flushes stdout only after `report` returns, which a
                // signal's default action never lets happen.
                let _ = std::io::stdout().flush();
                cancel::end_by(signal)
            }
        }
    }
}

/// End a run: a signal shows "interrupted" (spec: a cancellation shows
/// that rather than an error chain) and ends sb by that signal; a
/// command's own shutdown request exits quietly with its code; otherwise
/// the result decides, through [`report`] for an error.
///
/// Write to an anstream stream, so `--color` and `NO_COLOR` are honoured:
/// the block carries the theme's colour codes.
pub fn finish_run(
    shutdown: &Shutdown,
    error: Option<&(dyn Error + 'static)>,
    log_pointer: Option<&str>,
    out: &mut impl Write,
) -> RunEnd {
    if let Some(signal) = shutdown.signal() {
        let block = block("interrupted", [], log_pointer, theme::current());
        let _ = out.write_all(block.as_bytes());
        return RunEnd::Signal(signal);
    }
    if let Some(code) = shutdown.requested() {
        return RunEnd::Code(ExitCode::from(code));
    }
    match error {
        None => RunEnd::Code(ExitCode::SUCCESS),
        Some(err) => report(err, log_pointer, out).into(),
    }
}

/// The error and its causes, outermost first. Why not `Error::sources()`:
/// still unstable (`error_iter`); why not anyhow's `Chain`: cli-core takes
/// any `std::error::Error` and doesn't depend on anyhow.
/// A [`NoPointer`] is passed over for the error it wraps, so a quiet
/// exit or a [`Sensitive`](crate::log::Sensitive) error under one is
/// still found, and the lines shown are the same.
pub fn chain<'a>(
    err: &'a (dyn Error + 'static),
) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    let unwrapped = |e: &'a (dyn Error + 'static)| match e.downcast_ref::<NoPointer>() {
        Some(wrapper) => &*wrapper.0 as &(dyn Error + 'static),
        None => e,
    };
    std::iter::successors(Some(unwrapped(err)), move |&e| e.source().map(unwrapped))
}

/// An error whose cause the user reads on the terminal already, so its
/// block carries no log pointer: a playbook that ran attached and failed,
/// its own output above the block (the maintainer, 2026-11-18). The
/// caller chooses it for that one error, so every other failure keeps
/// its `details:` line. It shows as the error it wraps (its message, then
/// that error's causes): thiserror's `#[error(transparent)]`.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct NoPointer(Box<dyn Error + Send + Sync + 'static>);

/// `err` shown without the log pointer ([`NoPointer`]). A concrete error
/// only: an `anyhow::Error` isn't a `std::error::Error`, so it can't come
/// in boxed in anyhow's private wrapper, where [`chain`] couldn't see the
/// error it holds.
#[must_use]
pub fn no_pointer<E: Error + Send + Sync + 'static>(err: E) -> NoPointer {
    NoPointer(Box::new(err))
}

/// Whether `err`'s block leaves out the log pointer: a [`NoPointer`]
/// anywhere in its chain.
fn pointer_left_out(err: &(dyn Error + 'static)) -> bool {
    std::iter::successors(Some(err), |&e| e.source()).any(<dyn Error>::is::<NoPointer>)
}

/// An error writing sb's own output (stdout or stderr). Commands wrap their
/// output errors in it, so a broken pipe here (and only here) means the
/// reader of sb's output went away.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct OutputError(std::io::Error);

/// Mark an error as one writing sb's own output.
#[must_use]
pub fn output_error(err: std::io::Error) -> OutputError {
    OutputError(err)
}

/// The code an error ends the run with quietly, if it is a quiet exit: a
/// requested [`Exit`] anywhere in the chain, or a broken pipe on sb's own
/// output ([`OutputError`]). The reader went away (`sb ... | head`); Rust
/// ignores SIGPIPE, so this arrives as an error, and the run ends with the
/// code a process killed by SIGPIPE gets (128 + 13), as sb-go does. A broken
/// pipe anywhere else (a child sb writes to died) is a real failure, as in
/// sb-go, where only writes to fd 1 and 2 raise SIGPIPE. Why not `-Zon-broken-pipe=kill`:
/// unstable, so it would need an ADR
/// (<https://doc.rust-lang.org/beta/unstable-book/compiler-flags/on-broken-pipe.html>);
/// why not resetting SIGPIPE with libc: unsafe code, forbidden here. One
/// classification serves the screen ([`report`]) and the run log.
pub fn quiet_exit(err: &(dyn Error + 'static)) -> Option<u8> {
    if let Some(Exit(code)) = chain(err).find_map(|e| e.downcast_ref::<Exit>()) {
        return Some(*code);
    }
    chain(err)
        .filter_map(|e| e.downcast_ref::<OutputError>())
        .any(|e| e.0.kind() == std::io::ErrorKind::BrokenPipe)
        .then_some(141)
}

/// Print one error block (`✗` and the message, each cause on its own line,
/// then the log pointer; write to an anstream stream, so `--color` and
/// `NO_COLOR` are honoured) and return 1, or return a requested [`Exit`] code
/// quietly when one is anywhere in the chain.
pub fn report(
    err: &(dyn Error + 'static),
    log_pointer: Option<&str>,
    out: &mut impl Write,
) -> ExitCode {
    if let Some(code) = quiet_exit(err) {
        return ExitCode::from(code);
    }
    // Nothing better to do if stderr itself fails; the exit code still says so.
    let _ = out.write_all(error_block(err, log_pointer, theme::current()).as_bytes());
    ExitCode::from(1)
}

/// The error block for `err` in `theme`: `✗` and the message, each cause on
/// its own line, then the log pointer (none for a [`NoPointer`]). Why not anyhow's `{:#}` or `{:?}`:
/// one line, or numbered causes and a backtrace, neither the spec's format.
pub fn error_block(
    err: &(dyn Error + 'static),
    log_pointer: Option<&str>,
    theme: &Theme,
) -> String {
    let mut lines = shown_chain(err).into_iter();
    let headline = lines.next().unwrap_or_default();
    let log_pointer = log_pointer.filter(|_| !pointer_left_out(err));
    block(&headline, lines, log_pointer, theme)
}

/// The error and its causes as they may be shown, outermost first: a
/// [`Sensitive`](crate::log::Sensitive) error and everything below it
/// become one [`WITHHELD`](crate::log::WITHHELD) line (term-ui decision 8).
/// Belt and braces: the marker's own Display is already the placeholder
/// and it has no cause; stopping at it here keeps that true if it changes.
/// The lines are raw: cli-core's block escapes them in `render_block`, and
/// term-ui's runner draws them through its `DisplayText`, which splits a
/// cause at its newlines (escaping here would show those as `\n` there,
/// and escape text twice).
pub fn shown_chain(err: &(dyn Error + 'static)) -> Vec<String> {
    let mut lines = Vec::new();
    for e in chain(err) {
        if e.downcast_ref::<crate::log::Sensitive>().is_some() {
            lines.push(crate::log::WITHHELD.to_string());
            break;
        }
        lines.push(e.to_string());
    }
    lines
}

/// `text` made safe for sb's stderr on one line: the one way to put
/// arbitrary text there (the error block's lines, sb's `warning:` lines).
/// Control characters, invisible and direction marks are escaped
/// (`\u{1b}`, `\r`, `\n`), so the text stays on its one line and can't
/// forge one; quotes, apostrophes and backslashes pass as they are, so
/// escaping twice changes nothing.
///
/// It is cli-core's `config::escape` with quotes, apostrophes and
/// backslashes passed: a combining mark stays with its base character
/// (an NFD `Ame\u{301}lie`, Thai) and is escaped only at the start of a
/// line, right after one of those three or after an escaped character
/// (plan decision 40). Why not
/// [`escape_controls`](crate::config::escape_controls): it escapes those
/// three too (`isn\'t`), and escapes text escaped already a second time.
/// sb-config's `escape_controls` (crates/config/src/issue.rs) passes them
/// through for the same reason (one character at a time, so it escapes
/// every mark).
#[must_use]
pub fn escaped(text: &str) -> String {
    crate::config::escape(text, true)
}

/// The log pointer on a line of its own, `details: <pointer>`, labelled
/// and escaped as in the error block: for a command whose failures are
/// shown in a step tree and whose pointer comes once after it
/// (validate-config, `sb edit`).
#[must_use]
pub fn pointer_line(pointer: &str, theme: &Theme) -> String {
    let label = theme.style(Role::Muted);
    format!("{label}details:{label:#} {}\n", escaped(pointer))
}

fn block(
    headline: &str,
    causes: impl IntoIterator<Item = String>,
    log_pointer: Option<&str>,
    theme: &Theme,
) -> String {
    let causes = causes.into_iter().map(|cause| (Some("caused by:"), cause));
    let pointer = log_pointer.map(|pointer| (Some("details:"), pointer.to_string()));
    render_block(headline, causes.chain(pointer), theme)
}

/// sb's error block: the mark in the problem colour and the headline, then
/// indented lines, each with an optional muted label. A plain theme renders
/// no codes at all (anstyle renders an empty style as nothing). The
/// headline and every line's text are [`escaped`] (the labels are sb's).
fn render_block<'a>(
    headline: &str,
    lines: impl IntoIterator<Item = (Option<&'a str>, String)>,
    theme: &Theme,
) -> String {
    let (mark, label) = (theme.style(Role::Problem), theme.style(Role::Muted));
    let mut block = format!("{mark}✗{mark:#} {}\n", escaped(headline));
    for (name, text) in lines {
        let text = escaped(&text);
        let _ = match name {
            Some(name) => writeln!(block, "  {label}{name}{label:#} {text}"),
            None => writeln!(block, "  {text}"),
        };
    }
    block
}

#[cfg(test)]
mod tests;
