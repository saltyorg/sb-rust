//! `sb diag` and `sb install` interrupted (ansible spec, steps 7 and 8,
//! success criterion 4; module build M30, M31): Ctrl-C while the fake
//! playbook runs attached.
//! sb runs in a process group of its own, as a shell's foreground job, and
//! the terminal's Ctrl-C is SIGINT to that group, which is what these
//! tests send, as exec's own attached tests do (why not through a PTY: the
//! kernel's delivery to the group is the same, and the test then needs no
//! terminal; `crates/exec/tests/demo_attached.rs`). Root runs
//! (`SB_TEST_ROOT=1`).

use crate::common;
use crate::root_gate;
use crate::tag_cache;

use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ansible/tests/fixtures/fake-ansible-playbook"
);

/// `systemd-detect-virt -c` outside a container.
const NOT_LXC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/detect-virt/none"
);

/// sb's group, killed with SIGKILL if a test fails before sb ends (the fake is in
/// it too).
struct Group {
    pid: Pid,
    child: Option<Child>,
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = kill_process_group(self.pid, Signal::KILL);
            let _ = child.wait();
        }
    }
}

fn pid(raw: u32) -> Option<Pid> {
    i32::try_from(raw).ok().and_then(Pid::from_raw)
}

/// `sb <args>` in a group of its own with the fake in `mode`, waiting until
/// the fake has written its pid.
fn start(dir: &Path, mode: &str, args: &[&str]) -> Group {
    start_with(dir, mode, args, None)
}

/// [`start`], with the fake's exit code (also its code after a SIGTERM).
fn start_with(dir: &Path, mode: &str, args: &[&str], exit: Option<&str>) -> Group {
    start_in(dir, mode, args, exit, None)
}

/// Which repository's cache entry a test leaves stale, so `install` lists
/// its tags.
#[derive(Clone, Copy, PartialEq)]
enum Stale {
    /// No cache at all: Saltbox is listed first.
    Saltbox,
    /// Saltbox's entry valid, Sandbox's gone; the fake waits (in `mode`'s
    /// place, which is empty) only in the Sandbox checkout.
    Sandbox(&'static str),
    /// Both entries valid; a `saltbox_mod` directory whose listing (never
    /// cached) runs in the fake with this mode.
    Mod(&'static str),
}

/// [`start_with`], with one repository's cache entry `stale`.
fn start_in(
    dir: &Path,
    mode: &str,
    args: &[&str],
    exit: Option<&str>,
    stale: Option<Stale>,
) -> Group {
    let root = dir.join("saltbox");
    std::fs::create_dir_all(root.join("inventories/host_vars")).expect("root");
    let appdata = dir.join("appdata");
    // Both checkouts, with a cache valid for them: no listing runs.
    tag_cache::seed(&root, &appdata.join("sandbox"));
    match stale {
        None => {}
        Some(Stale::Saltbox) => {
            std::fs::remove_file(root.join("cache.json")).expect("no cache");
            tag_cache::listing(&root, &tag_cache::SALTBOX_TAGS);
        }
        Some(Stale::Sandbox(mode)) => {
            let sandbox = appdata.join("sandbox");
            let path = root.join("cache.json");
            let mut cache: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("cache"))
                    .expect("JSON");
            let key = sandbox.display().to_string();
            cache.as_object_mut().expect("object").remove(&key);
            std::fs::write(&path, cache.to_string()).expect("cache");
            tag_cache::listing(&sandbox, &tag_cache::SANDBOX_TAGS);
            std::fs::write(sandbox.join(".fake-ansible/FAKE_ANSIBLE_MODE"), mode).expect("mode");
        }
        Some(Stale::Mod(mode)) => {
            let modded = appdata.join("saltbox_mod");
            tag_cache::listing(&modded, &["jf"]);
            std::fs::write(modded.join(".fake-ansible/FAKE_ANSIBLE_MODE"), mode).expect("mode");
        }
    }
    std::fs::write(
        root.join("inventories/host_vars/localhost.yml"),
        format!("server_appdata_path: {}\n", appdata.display()),
    )
    .expect("inventory");
    let logs = dir.join("logs");
    std::fs::create_dir_all(&logs).expect("logs");
    let mut cmd = common::sb();
    cmd.args(args)
        // install's LXC check: not in a container.
        .env("PATH", {
            // Prepends the test's stand-in directory ahead of the inherited PATH.
            let own = std::env::var_os("PATH").unwrap_or_default();
            std::env::join_paths(
                std::iter::once(std::path::PathBuf::from(NOT_LXC))
                    .chain(std::env::split_paths(&own)),
            )
            .expect("a PATH")
        })
        .env("SB_SALTBOX_DIR", &root)
        .env("SB_LOG_DIR", &logs)
        .env("SB_ANSIBLE_PLAYBOOK", FAKE)
        .env("FAKE_ANSIBLE_LOG", dir.join("argv"))
        .env("FAKE_ANSIBLE_MODE", mode)
        .env("FAKE_ANSIBLE_EXIT", exit.unwrap_or_default())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn().expect("run sb");
    let mut group = Group {
        pid: pid(child.id()).expect("pid"),
        child: Some(child),
    };
    let pid_file = dir.join("argv.pid");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !pid_file.exists() {
        let child = group.child.as_mut().expect("running");
        let ended = child.try_wait().expect("check sb").is_some();
        if ended || Instant::now() >= deadline {
            // The group goes first, so no fake holds sb's pipes open.
            let _ = kill_process_group(group.pid, Signal::KILL);
            let output = group.child.take().expect("running").wait_with_output();
            let output = output.expect("sb's output");
            panic!(
                "the fake didn't start ({}): {}\nsb's stdout:\n{}\nsb's stderr:\n{}",
                if ended { "sb ended first" } else { "timed out" },
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    group
}

/// sb's end within 15 s, with what it printed (read on a thread, so a
/// hung sb fails the test instead of hanging it). Why not `assert_cmd`'s
/// `timeout`: it waits inside `output()`, so no signal can be sent while
/// sb runs, and on a timeout it kills sb alone, not the group the fake is
/// in (as `crates/exec/tests/demo_attached.rs` waits).
fn end(mut group: Group) -> (ExitStatus, String, String) {
    let child = group.child.take().expect("running");
    let (sent, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(child.wait_with_output());
    });
    let Ok(output) = read.recv_timeout(Duration::from_secs(15)) else {
        let _ = kill_process_group(group.pid, Signal::KILL);
        panic!("sb didn't end");
    };
    let output = output.expect("sb's output");
    (
        output.status,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        console::strip_ansi_codes(&String::from_utf8_lossy(&output.stderr)).into_owned(),
    )
}

fn press_ctrl_c(group: &Group) {
    kill_process_group(group.pid, Signal::INT).expect("SIGINT");
}

/// Ctrl-C with Ansible's own handling (it prints "User interrupted
/// execution" and exits 99): sb waits for it, passes 99 through with
/// exec's block and `Ansible was interrupted.`, and doesn't end by SIGINT.
#[test]
fn ctrl_c_passes_ansibles_99_through() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start(dir.path(), "interrupt", &["diag"]);
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(status.code(), Some(99), "{status:?} {stderr}");
    assert!(stderr.contains("User interrupted execution"), "{stderr}");
    assert!(stderr.contains("exited with code 99"), "{stderr}");
    assert!(
        stderr.trim_end().ends_with("Ansible was interrupted."),
        "{stderr}"
    );
    assert!(!stdout.contains("executed successfully"), "{stdout}");
}

/// Ctrl-C with a playbook that dies of it: sb ends by SIGINT (130 to a
/// shell), with cli-core's interruption and no hint.
#[test]
fn ctrl_c_a_playbook_dies_of_ends_sb_by_sigint() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start(dir.path(), "wait", &["diag"]);
    press_ctrl_c(&group);
    let (status, _, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(stderr.contains("interrupted"), "{stderr}");
    assert!(!stderr.contains("Scroll up"), "{stderr}");
    let log = std::fs::read_to_string(dir.path().join("logs/sb.log")).unwrap_or_default();
    assert!(log.contains(r#"outcome="interrupted (exit 130)""#), "{log}");
}

/// A SIGTERM to sb alone reaches the playbook as a SIGTERM; sb then ends
/// by its signal (143 to a shell).
#[test]
fn a_sigterm_to_sb_reaches_the_playbook() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start(dir.path(), "wait", &["diag"]);
    kill_process(group.pid, Signal::TERM).expect("SIGTERM");
    let (status, _, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::TERM.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the playbook got SIGTERM"
    );
}

/// Ctrl-C during `sb install`'s first playbook: Ansible's 99 passes
/// through and the later playbooks don't run (spec, step 7).
#[test]
fn ctrl_c_during_install_stops_the_later_playbooks() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start(dir.path(), "interrupt", &["install", "plex", "sandbox-b"]);
    press_ctrl_c(&group);
    let (status, _, stderr) = end(group);
    assert_eq!(status.code(), Some(99), "{status:?} {stderr}");
    assert!(
        stderr.trim_end().ends_with("Ansible was interrupted."),
        "{stderr}"
    );
    assert!(dir.path().join("argv.0").exists(), "Saltbox ran");
    assert!(!dir.path().join("argv.1").exists(), "Sandbox didn't");
}

/// A SIGTERM to sb that the playbook survives with exit 0: exec counts the
/// run as interrupted whatever its code, so sb runs no later playbook,
/// prints no `Executing...` line for it, and ends by its signal.
#[test]
fn a_sigterm_between_playbooks_runs_no_more() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start_with(
        dir.path(),
        "wait",
        &["install", "plex", "sandbox-b"],
        Some("0"),
    );
    kill_process(group.pid, Signal::TERM).expect("SIGTERM");
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::TERM.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the playbook got SIGTERM"
    );
    assert!(!dir.path().join("argv.1").exists(), "Sandbox didn't run");
    assert_eq!(
        stdout.matches("Executing Ansible playbook").count(),
        1,
        "{stdout}"
    );
}

/// Ctrl-C while `install` lists Saltbox's tags (a `capture` child in its
/// own group, which the terminal's SIGINT doesn't reach): sb stops the
/// listing with SIGTERM, the step ends interrupted, sb ends by SIGINT,
/// and no playbook runs (spec, step 8).
#[test]
fn ctrl_c_during_the_tag_listing_runs_nothing() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start_in(
        dir.path(),
        "wait",
        &["install", "plex"],
        None,
        Some(Stale::Saltbox),
    );
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(stderr.contains("Updating Saltbox tags cache"), "{stderr}");
    assert!(stderr.contains("interrupted"), "{stderr}");
    let listing = std::fs::read(dir.path().join("argv.0")).expect("the listing ran");
    assert!(
        String::from_utf8_lossy(&listing).contains("--list-tags"),
        "the first run was the listing"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the listing got SIGTERM"
    );
    // Sandbox's listing may have run at once with Saltbox's (ansible
    // decision 22), stopped with it: listings only, no playbook.
    assert_only_listings(dir.path(), &["saltbox.yml", "sandbox.yml"]);
    assert!(!stdout.contains("Executing"), "{stdout}");
    assert!(
        !dir.path().join("saltbox/cache.json").exists(),
        "nothing written"
    );
}

/// Ctrl-C while `install` lists Sandbox's tags, Saltbox's cached: a
/// Sandbox failure counts as no tags, but an interruption still ends the
/// run, by SIGINT, with no playbook run (spec, step 8).
#[test]
fn ctrl_c_during_sandboxs_listing_runs_nothing() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start_in(
        dir.path(),
        "",
        &["install", "plex"],
        None,
        Some(Stale::Sandbox("wait")),
    );
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(stderr.contains("Updating Sandbox tags cache"), "{stderr}");
    assert!(
        !stderr.contains("Updating Saltbox"),
        "Saltbox's was cached: {stderr}"
    );
    let listing = std::fs::read(dir.path().join("argv.0")).expect("the listing ran");
    let listing = String::from_utf8_lossy(&listing);
    assert!(listing.contains("sandbox.yml") && listing.contains("--list-tags"));
    assert!(
        dir.path().join("argv.term").exists(),
        "the listing got SIGTERM"
    );
    assert!(!dir.path().join("argv.1").exists(), "no playbook ran");
    assert!(!stdout.contains("Executing"), "{stdout}");
}

/// Ctrl-C while `sb list -m` lists `saltbox_mod`'s tags (no step, never
/// cached): the listing gets SIGTERM, sb ends by SIGINT and prints no
/// listing.
#[test]
fn ctrl_c_during_the_mod_listing_ends_sb_list() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start_in(
        dir.path(),
        "",
        &["list", "-m"],
        None,
        Some(Stale::Mod("wait")),
    );
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the listing got SIGTERM"
    );
    assert_eq!(stdout, "", "nothing listed");
}

/// Ctrl-C while `sb list -m` lists Saltbox's tags: no later repository
/// starts a child (Sandbox's listing, `saltbox_mod`'s), and sb ends by
/// SIGINT with nothing listed.
#[test]
fn ctrl_c_during_sb_lists_first_listing_starts_no_other() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    std::fs::create_dir_all(dir.path().join("appdata/saltbox_mod")).expect("saltbox_mod");
    let group = start_in(
        dir.path(),
        "wait",
        &["list", "-m"],
        None,
        Some(Stale::Saltbox),
    );
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the listing got SIGTERM"
    );
    // Sandbox's listing may have run at once with Saltbox's (ansible
    // decision 22), stopped with it; `saltbox_mod`'s didn't start.
    assert_only_listings(dir.path(), &["saltbox.yml", "sandbox.yml"]);
    assert_eq!(stdout, "", "nothing listed");
}

/// Ctrl-C while `sb list --refresh` lists Saltbox's tags over a valid
/// cache: as a rebuild's (decision 21): no later repository starts a
/// child, the cache is left as it was, and sb ends by SIGINT with
/// nothing listed.
#[test]
fn ctrl_c_during_a_refresh_starts_no_other_listing() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("dir");
    let group = start(dir.path(), "wait", &["list", "--refresh"]);
    let cache = dir.path().join("saltbox/cache.json");
    let before = std::fs::read_to_string(&cache).expect("cache");
    press_ctrl_c(&group);
    let (status, stdout, stderr) = end(group);
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?} {stderr}"
    );
    assert!(
        dir.path().join("argv.term").exists(),
        "the listing got SIGTERM"
    );
    // Sandbox's listing runs at once with Saltbox's (ansible decision
    // 22), stopped with it: nothing but the two listings.
    assert_only_listings(dir.path(), &["saltbox.yml", "sandbox.yml"]);
    assert_eq!(stdout, "", "nothing listed");
    assert_eq!(std::fs::read_to_string(&cache).expect("cache"), before);
}

/// Every run the fake recorded in `dir` was a tag listing of one of
/// `playbooks`, each at most once, and one ran. At once either may have
/// been the one waiting when Ctrl-C came, and the other stopped before
/// its record.
fn assert_only_listings(dir: &Path, playbooks: &[&str]) {
    let mut seen = Vec::new();
    for n in 0.. {
        let Ok(bytes) = std::fs::read(dir.join(format!("argv.{n}"))) else {
            break;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let args: Vec<&str> = text.split('\0').collect();
        // The working directory, `$0`, the playbook, then its arguments.
        assert_eq!(
            args.get(3..6),
            Some(&["--become", "--list-tags", "--skip-tags=always"][..]),
            "a listing: {args:?}"
        );
        assert!(playbooks.contains(&args[2]), "{args:?}");
        assert!(!seen.contains(&args[2].to_owned()), "listed once: {args:?}");
        seen.push(args[2].to_owned());
    }
    assert!(!seen.is_empty(), "a listing ran");
}
