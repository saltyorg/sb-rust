//! Root relaunch for commands that need it (spec: startup step 3).
//!
//! `--help`, `version` and completion run as the calling user. Every other
//! command, when not root, replaces sb with
//! `sudo -u root --preserve-env=VISUAL,EDITOR,SB_COLOR_PROFILE,NO_COLOR
//! <exe> <args>`, `--invoked-as=<name>` first when sb was run under
//! another file name than `<exe>`'s ([`INVOKED_AS`]). sb-go
//! spawns sudo as a child and forwards its exit code (host/system.go
//! `RelaunchAsRoot`); sb-rust execs instead, so signals and the exit code
//! belong to the real run and nothing of the first process is left. If
//! sudo asks for a password, the user answers its own prompt.
//!
//! `-u root` asks sudo for root explicitly: sudo runs the command as
//! `runas_default` "if the -u option is not specified" (sudoers(5)), which
//! a sudoers rule can set to another user, and the relaunched sb would then
//! relaunch again and again. With `-u root` sudo runs sb as root or
//! refuses, so no loop marker is needed (exec spec, decision 6;
//! docs/platform-notes/exec-processes.md). sb-go passes no `-u` and has no
//! guard.
//! Why not the `sudo` crate: it hardcodes /usr/bin/sudo, spawns rather than
//! execs and can't pass `--preserve-env`.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Whether to relaunch through sudo: the command needs root and the
/// effective user isn't root.
#[must_use]
pub fn needs_relaunch(needs_root: bool, euid: u32) -> bool {
    needs_root && euid != 0
}

/// This process's effective user ID (rustix, no unsafe libc call).
#[must_use]
pub fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Keep a root run out of core dumps: a crash (a SIGABRT from a failed
/// re-raise, a SIGSEGV) would otherwise write sb's memory, its secrets
/// included, wherever `core_pattern` points. Not dumpable
/// (`PR_SET_DUMPABLE` 0) stops every dump, a piped `core_pattern` (apport,
/// systemd-coredump) too
/// (<https://docs.rs/rustix/1.1.6/rustix/process/fn.set_dumpable_behavior.html>);
/// should that fail, `RLIMIT_CORE` 0 still stops file dumps
/// (<https://docs.rs/rustix/1.1.6/rustix/process/fn.setrlimit.html>). The
/// kernel makes a process dumpable again at `execve`, so the children sb
/// runs are unaffected (prctl(2), `PR_SET_DUMPABLE`).
///
/// # Errors
///
/// The OS error when neither the dumpable flag nor `RLIMIT_CORE` could be
/// set.
pub fn no_core_dumps() -> std::io::Result<()> {
    use rustix::process::{DumpableBehavior, set_dumpable_behavior};
    no_core_dumps_by(|| set_dumpable_behavior(DumpableBehavior::NotDumpable))
}

/// [`no_core_dumps`] with its first way given, so the fallback is tested.
fn no_core_dumps_by(not_dumpable: impl FnOnce() -> rustix::io::Result<()>) -> std::io::Result<()> {
    use rustix::process::{Resource, Rlimit, setrlimit};
    not_dumpable()
        .or_else(|_| {
            setrlimit(
                Resource::Core,
                Rlimit {
                    current: Some(0),
                    maximum: Some(0),
                },
            )
        })
        .map_err(std::io::Error::from)
}

/// sudo's arguments: root asked for explicitly, the user's editor choice,
/// colour profile and `NO_COLOR` kept (sudo's `env_reset` drops them, which
/// sb-go also loses; maintainer, 2026-10-30), then sb and its arguments
/// unchanged.
#[must_use]
pub fn sudo_args(exe: &Path, args: &[OsString]) -> Vec<OsString> {
    let mut all = vec![
        OsString::from("-u"),
        OsString::from("root"),
        OsString::from("--preserve-env=VISUAL,EDITOR,SB_COLOR_PROFILE,NO_COLOR"),
        exe.into(),
    ];
    all.extend(args.iter().cloned());
    all
}

/// The long name of sb's hidden option that carries the name sb was
/// invoked as into the root run (completion spec, "Names"). sb's `Cli`
/// declares it; only the relaunch passes it.
pub const INVOKED_AS: &str = "invoked-as";

/// The root run's arguments from this run's `argv`: its arguments after
/// argv[0], with `--invoked-as=<name>` first when argv[0]'s file name
/// differs from `exe`'s. `exe` is `current_exe`, `/proc/self/exe` on
/// Linux, a symlink's target: run as `sb3 -> /opt/x/sb`, sudo would run
/// `/opt/x/sb` with that as argv[0], and the name `sb3` would be lost
/// (sudo passes a command's argv as given). An argument, not a variable
/// through `--preserve-env` or the symlink's path: under a sudoers rule
/// naming sb's path without SETENV, sudo refuses both, and a rule naming
/// a command without arguments allows any (sudoers(5), `Cmnd_List`;
/// docs/platform-notes/exec-processes.md). A run with sb's own name
/// passes its arguments unchanged.
fn relaunch_args(exe: &Path, argv: Vec<OsString>) -> Vec<OsString> {
    let mut argv = argv.into_iter();
    let invoked = argv.next();
    let name = invoked.as_deref().map(Path::new).and_then(Path::file_name);
    let mut relaunched = Vec::new();
    if let Some(name) = name.filter(|name| Some(*name) != exe.file_name()) {
        let mut arg = OsString::from(format!("--{INVOKED_AS}="));
        arg.push(name);
        relaunched.push(arg);
    }
    relaunched.extend(argv);
    relaunched
}

/// The relaunch couldn't make this run root.
#[derive(Debug, thiserror::Error)]
pub enum RelaunchError {
    #[error("could not relaunch as root through sudo")]
    Exec(#[source] std::io::Error),
}

/// Startup step 3: when the command needs root and this isn't root, hand
/// this executable and its arguments ([`relaunch_args`]: the name it was
/// invoked as carried) to `exec` ([`relaunch_as_root`] in
/// sb), which only returns on failure. `Ok` means run the command here.
///
/// # Errors
///
/// [`RelaunchError::Exec`] when a relaunch is needed and this executable's
/// path can't be found or `exec` returns.
pub fn ensure_root(
    needs_root: bool,
    euid: u32,
    exec: impl FnOnce(&Path, &[OsString]) -> std::io::Error,
) -> Result<(), RelaunchError> {
    if !needs_relaunch(needs_root, euid) {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(RelaunchError::Exec)?;
    let args = relaunch_args(&exe, std::env::args_os().collect());
    Err(RelaunchError::Exec(exec(&exe, &args)))
}

/// Replace this process with sudo running sb again (found on `PATH`, as
/// sb-go does). Returns only if the exec failed
/// (<https://doc.rust-lang.org/std/os/unix/process/trait.CommandExt.html#tymethod.exec>).
#[must_use]
pub fn relaunch_as_root(exe: &Path, args: &[OsString]) -> std::io::Error {
    #[expect(
        clippy::disallowed_methods,
        reason = "replaces this process with sudo before the command runs; cli-core can't use sb-exec, which depends on it (CONSTRAINTS.md E3)"
    )]
    Command::new(OsStr::new("sudo"))
        .args(sudo_args(exe, args))
        .exec()
}

#[cfg(test)]
mod tests;
