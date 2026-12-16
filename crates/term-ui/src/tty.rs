//! The terminal sb draws on, while the runner is live (term-ui spec,
//! "Terminal restore"): the echo off (`ECHO`, and `ECHONL` for Enter), so
//! keys typed mid-run don't land in the live area and leave stale lines
//! when it is redrawn; the control-character echo (`ECHOCTL`) off, so
//! Ctrl-C doesn't echo `^C` into the tree; and the cursor hidden. All put
//! back at every ending, and by cli-core's restore hook on a second Ctrl-C.
//! Canonical mode and `ISIG` stay on: what is typed waits in the input
//! queue, and Ctrl-C still signals. The restore discards that queue
//! (`TCSAFLUSH`): whatever is unread on the terminal when the run ends,
//! keys typed before the run quieted it included, never reaches the shell
//! after sb ends.
//! The local-mode flags: <https://man7.org/linux/man-pages/man3/termios.3.html>
//!
//! proto-runner's reviewed guard (tcgetattr/tcsetattr through rustix's
//! termios wrappers; UNVERIFIED there against tmux), with two changes: the
//! terminal is stderr's, which the runner draws on, not stdin's (a pipe
//! under `curl … | sudo bash`); and it is touched only from the terminal's
//! foreground process group (sb-go's `tty.go` guard), so a background sb
//! never stops on SIGTTOU. Why not crossterm's `enable_raw_mode`: raw mode
//! clears ISIG, so Ctrl-C would stop sending SIGINT.
//! <https://docs.rs/rustix/1.1.6/rustix/termios/fn.tcsetattr.html>

use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr};

/// Shows the cursor (DECTCEM), the bytes console's `Term::show_cursor`
/// writes. Why not that call: it writes through `io::stderr()` (console
/// 0.16.6 term.rs `write_through_common`), whose lock cli-core's restore
/// hooks must not take.
const SHOW_CURSOR: &[u8] = b"\x1b[?25h";
/// Hides the cursor.
const HIDE_CURSOR: &[u8] = b"\x1b[?25l";

/// Whether sb is in the foreground of stderr's terminal: only then may it
/// change the terminal's modes (from the background, `tcsetattr` stops the
/// process with SIGTTOU). Checked again at every restore, since a user can
/// move sb to the background mid-run (Ctrl-Z, then `bg`).
fn in_foreground() -> bool {
    tcgetpgrp(rustix::stdio::stderr()).is_ok_and(|group| group == rustix::process::getpgrp())
}

/// What the runner changed on the terminal, to put back: the modes it
/// found, or nothing when it changed nothing (not a terminal, or not in
/// the foreground), or once it has put them back.
#[derive(Clone, Default)]
pub(crate) struct Saved(Option<Termios>);

impl Saved {
    /// Quiet the terminal on stderr, if it is one and sb is in its
    /// foreground: the echoes off, the cursor hidden. A failed `tcsetattr`
    /// changed nothing (it fails only when none of the changes was made:
    /// <https://pubs.opengroup.org/onlinepubs/9799919799/functions/tcsetattr.html>),
    /// so nothing is put back then.
    pub fn quiet() -> Self {
        let stderr = rustix::stdio::stderr();
        if !in_foreground() {
            return Saved(None);
        }
        let Ok(original) = tcgetattr(stderr) else {
            return Saved(None);
        };
        let mut quiet = original.clone();
        // Each echo flag off. A loop, not `ECHO | ECHONL | ECHOCTL`: with
        // distinct bits `^` gives the same set, a mutant no test can catch.
        for echo in [LocalModes::ECHO, LocalModes::ECHONL, LocalModes::ECHOCTL] {
            quiet.local_modes.remove(echo);
        }
        if tcsetattr(stderr, OptionalActions::Now, &quiet).is_err() {
            return Saved(None);
        }
        write_all(HIDE_CURSOR);
        Saved(Some(original))
    }

    /// Put the terminal back, once: the cursor shown and its modes, the
    /// modes only from the foreground (in the background a job-control
    /// shell puts its own modes back, and `fg` restores the job's), and
    /// whatever is unread on the terminal discarded with them. Writes
    /// through stderr's descriptor, not std's `stderr()`, whose lock a
    /// stuck writer may hold (cli-core's restore hooks run beside it).
    pub fn restore(&mut self) {
        self.put_back(false);
    }

    /// After a forced exit: also end the live area's last line, so the
    /// shell's prompt starts on a line of its own.
    pub fn restore_for_exit(&mut self) {
        self.put_back(true);
    }

    /// Nothing at all when nothing was changed (or it was put back).
    /// The cursor is shown from the background too: with `TOSTOP` on, the
    /// live drawing has already stopped a background sb, and `fg` brings
    /// it back to this restore.
    fn put_back(&mut self, end_line: bool) {
        if let Some(original) = self.0.take() {
            if end_line {
                write_all(b"\r\n");
            }
            write_all(SHOW_CURSOR);
            // `Flush` (TCSAFLUSH): the modes set once the output is drawn,
            // and the terminal's unread input discarded. Every ending comes
            // here, the forced exit's hook included.
            // <https://docs.rs/rustix/1.1.6/rustix/termios/enum.OptionalActions.html#variant.Flush>
            // Precedent: apt puts the terminal back after dpkg the same way
            // (apt 2.7.14, `pkgDPkgPM::StopPtyMagic`,
            // <https://salsa.debian.org/apt-team/apt/-/blob/2.7.14/apt-pkg/deb/dpkgpm.cc>);
            // sb-go's live views are Bubble Tea programs (its go.mod's
            // charm.land/bubbletea/v2 v2.1.0), which read the keys
            // themselves and leave none for the shell.
            if in_foreground() {
                let _ = rustix::io::retry_on_intr(|| {
                    tcsetattr(rustix::stdio::stderr(), OptionalActions::Flush, &original)
                });
            }
        }
    }

    /// Whether anything was changed and not yet put back.
    pub fn changed(&self) -> bool {
        self.0.is_some()
    }
}

/// Write all of `bytes` to stderr's descriptor, giving up on an error
/// (nothing better to do while restoring).
fn write_all(bytes: &[u8]) {
    write_all_with(bytes, |rest| {
        rustix::io::write(rustix::stdio::stderr(), rest)
    });
}

/// [`write_all`] through `write`.
/// A write a signal handler interrupted (`EINTR`) is made again, rustix's
/// `retry_on_intr` (<https://docs.rs/rustix/1.1.6/rustix/io/fn.retry_on_intr.html>):
/// a signal mid-restore (SIGWINCH, the first Ctrl-C) mustn't leave the
/// cursor hidden.
fn write_all_with(mut bytes: &[u8], mut write: impl FnMut(&[u8]) -> rustix::io::Result<usize>) {
    while !bytes.is_empty() {
        match rustix::io::retry_on_intr(|| write(bytes)) {
            Ok(0) | Err(_) => return,
            Ok(written) => bytes = &bytes[written..],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write a signal interrupted (`EINTR`) is made again, so the
    /// cursor is shown whole.
    #[test]
    fn an_interrupted_write_is_made_again() {
        let mut calls = 0;
        let mut written = Vec::new();
        write_all_with(SHOW_CURSOR, |bytes| {
            calls += 1;
            match calls {
                1 | 3 => Err(rustix::io::Errno::INTR),
                2 => {
                    written.extend_from_slice(&bytes[..2]);
                    Ok(2)
                }
                _ => {
                    written.extend_from_slice(bytes);
                    Ok(bytes.len())
                }
            }
        });
        assert_eq!(written, SHOW_CURSOR);
    }

    /// Any other error gives up.
    #[test]
    fn a_failed_write_gives_up() {
        let mut calls = 0;
        write_all_with(SHOW_CURSOR, |_| {
            calls += 1;
            Err(rustix::io::Errno::IO)
        });
        assert_eq!(calls, 1);
    }
}
