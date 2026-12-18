use super::*;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

/// Leaves this test process not dumpable for the tests after it:
/// harmless to them, but a debugger can't attach to a later one.
#[test]
fn a_run_without_core_dumps_is_not_dumpable() {
    use rustix::process::{DumpableBehavior, dumpable_behavior};
    no_core_dumps().expect("prctl");
    assert_eq!(
        dumpable_behavior().ok(),
        Some(DumpableBehavior::NotDumpable)
    );
}

/// Should prctl fail, the core limit is 0 (this process keeps it).
#[test]
fn without_prctl_the_core_limit_is_0() {
    use rustix::process::{Resource, getrlimit};
    no_core_dumps_by(|| Err(rustix::io::Errno::INVAL)).expect("setrlimit");
    assert_eq!(getrlimit(Resource::Core).current, Some(0));
}

/// The kernel makes `/proc/self` belong to the process's effective
/// user, an independent view of the same ID.
#[test]
fn effective_uid_is_this_process_owner() {
    use std::os::unix::fs::MetadataExt;
    let owner = std::fs::metadata("/proc/self").expect("/proc/self").uid();
    assert_eq!(effective_uid(), owner);
}

#[test]
fn a_root_command_relaunches_when_not_root() {
    assert!(needs_relaunch(true, 1000));
}

#[test]
fn root_itself_never_relaunches() {
    assert!(!needs_relaunch(true, 0));
}

#[test]
fn an_unprivileged_command_never_relaunches() {
    assert!(!needs_relaunch(false, 1000));
}

/// Not root and the command needs it: exec is called with sb and its
/// arguments; if exec fails, the error says so (sb-go: "Error
/// relaunching as root").
#[test]
fn ensure_root_execs_and_reports_a_failed_exec() {
    let mut seen = None;
    let err = ensure_root(true, 1000, |exe, args| {
        seen = Some((exe.to_path_buf(), args.to_vec()));
        std::io::Error::from(std::io::ErrorKind::NotFound)
    })
    .expect_err("exec failed");
    let (exe, args) = seen.expect("exec called");
    assert_eq!(exe, std::env::current_exe().expect("exe"));
    assert_eq!(args, std::env::args_os().skip(1).collect::<Vec<_>>());
    assert_eq!(err.to_string(), "could not relaunch as root through sudo");
    assert_eq!(
        std::error::Error::source(&err).map(ToString::to_string),
        Some(std::io::Error::from(std::io::ErrorKind::NotFound).to_string())
    );
}

/// Root already, or a command that doesn't need it: run here, no exec.
#[test]
fn ensure_root_runs_here_when_no_relaunch_is_needed() {
    for (needs_root, euid) in [(true, 0), (false, 1000)] {
        let result = ensure_root(needs_root, euid, |_, _| panic!("exec must not be called"));
        assert!(result.is_ok(), "{needs_root} {euid}");
    }
}

/// A run through a symlink (`sb3`, whose target's file is `sb`) hands
/// its name over as `--invoked-as=<name>` before its arguments; a run
/// whose argv[0] has the executable's own file name hands over its
/// arguments as they are (completion spec, "Names"). The name is
/// argv[0]'s file name, bytes as they are.
#[test]
fn a_run_under_another_name_hands_its_name_over() {
    let args = |argv: &[&[u8]]| -> Vec<OsString> {
        argv.iter()
            .map(|arg| OsString::from_vec(arg.to_vec()))
            .collect()
    };
    let exe = Path::new("/opt/x/sb");
    assert_eq!(
        relaunch_args(exe, args(&[b"sb3", b"update", b"-e"])),
        args(&[b"--invoked-as=sb3", b"update", b"-e"])
    );
    assert_eq!(
        relaunch_args(exe, args(&[b"/usr/local/bin/sb3", b"update"])),
        args(&[b"--invoked-as=sb3", b"update"])
    );
    assert_eq!(
        relaunch_args(exe, args(&[b"/usr/local/bin/s\xffb", b"update"])),
        args(&[b"--invoked-as=s\xffb", b"update"])
    );
    for same in [&b"sb"[..], b"./target/release/sb", b"/opt/x/sb"] {
        assert_eq!(
            relaunch_args(exe, args(&[same, b"update"])),
            args(&[b"update"]),
            "{same:?}"
        );
    }
    assert_eq!(relaunch_args(exe, args(&[])), args(&[]));
    assert_eq!(
        relaunch_args(exe, args(&[b"", b"update"])),
        args(&[b"update"])
    );
}

/// sb-go's `sudo --preserve-env=VISUAL,EDITOR <exe> <args...>`, asking
/// for root explicitly (`-u root`, exec decision 6), the arguments
/// passed through unchanged (including ones that aren't UTF-8).
#[test]
fn sudo_gets_sb_go_arguments() {
    let odd = OsString::from_vec(b"x\xffy".to_vec());
    let args = sudo_args(
        Path::new("/usr/local/bin/sb"),
        &[OsString::from("install"), OsString::from("-e"), odd.clone()],
    );
    assert_eq!(
        args,
        [
            OsString::from("-u"),
            OsString::from("root"),
            OsString::from("--preserve-env=VISUAL,EDITOR,SB_COLOR_PROFILE,NO_COLOR"),
            OsString::from("/usr/local/bin/sb"),
            OsString::from("install"),
            OsString::from("-e"),
            odd,
        ]
    );
}
