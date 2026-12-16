//! `sb docker start`, `stop` and `restart` interrupted on a terminal
//! (docker spec, "Start, stop and restart", success criterion 6; plan
//! Task 7): a SIGINT or SIGTERM while sb waits on a job, on a delayed
//! request answer or on `systemctl` ends the run quickly with the open
//! steps interrupted, sb dying by the signal (`$?` 130 or 143; exec
//! decision 7) and the terminal put back; a job asked for gets decision
//! 5's notice, the service check doesn't. A second signal while a
//! stand-in `systemctl` ignores SIGTERM: exec's forced-exit hook SIGKILLs
//! it. Terminal runs go through util-linux `script`, as the
//! validate-config signal tests (why not portable-pty or rexpect:
//! crates/term-ui/tests/signals.rs). That sb dies by the signal itself,
//! not by exiting 130 or 143, is cli-core's tests' to show (exec decision
//! 7; a shell prints the same `$?` for both). Root runs
//! (`SB_TEST_ROOT=1`), the controller sb-docker's fake, never the real
//! one; each stand-in `systemctl` leaves a marker, so a test knows the
//! stand-in ran and not the host's.

use crate::common;
use crate::processes;
use crate::root_gate;

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use processes::{KillOnDrop, StandIn, gone, wait_for};
use rustix::process::{Pid, Signal, kill_process};
use sb_cli_core::testing::ChildOutput;
use sb_docker::testing::controller::{Answer, FakeController};

const UNIT: &str = "saltbox_managed_docker_controller.service";
const JOB: &str = r#"{"job_id":"job-1","status":"pending"}"#;

/// The shortest wait a signal here must cut short: the 5 s between polls,
/// and exec's 5 s grace for a `systemctl` that ignores SIGTERM (the
/// request's answer is held 30 s).
const SHORTEST_WAIT: Duration = Duration::from_secs(5);

/// How long sb itself may take to end after the signal: the request or
/// the wait is dropped at once, and `systemctl` gets exec's SIGTERM. The
/// test checks that the wait was cut short, not the spec's second (docker
/// spec: within a second), which a loaded host can't keep: half the
/// shortest wait it cuts short, after a run
/// of `sb version` timed here and now, so a loaded host's costs are on
/// both sides (exec's groups.rs, `on_sigterm`): an end that waited takes
/// the whole wait. Timed to sb's own end, not to `script`'s teardown.
fn ends_within() -> Duration {
    let start = Instant::now();
    let out = common::sb().arg("version").output().expect("sb version");
    assert!(out.status.success(), "sb version: {out:?}");
    start.elapsed() + SHORTEST_WAIT / 2
}

/// The last drawing of the step row starting `start` (live frames are
/// redrawn with cursor codes, so a row is cut out rather than taken as a
/// line).
fn last_row<'a>(plain: &'a str, start: &str) -> Option<&'a str> {
    let at = plain.rfind(start)?;
    let rest = &plain[at + start.len()..];
    let end = rest
        .find(['├', '╰', '│', '✓', '✗', '\r', '\n'])
        .unwrap_or(rest.len());
    Some(&plain[at..at + start.len() + end])
}

/// The exit code `echo EXIT=$?` printed.
fn exit_code(text: &str) -> Option<i32> {
    let rest = text.split("EXIT=").nth(1)?;
    rest.trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// The echo and the control-character echo are on again (`stty -a` after
/// the run).
fn echo_restored(text: &str) -> bool {
    let modes = text.rsplit("EXIT=").next().unwrap_or_default();
    let on = |mode: &str| modes.split_whitespace().any(|m| m == mode);
    on("echo") && on("echoctl")
}

/// The cursor was hidden while live, and shown again after the last time.
fn cursor_hidden_then_shown(text: &str) -> bool {
    match (text.rfind("\x1b[?25l"), text.rfind("\x1b[?25h")) {
        (Some(hidden), Some(shown)) => shown > hidden,
        _ => false,
    }
}

/// A test's world: a stand-in `systemctl` running `script` after checking
/// sb-go's arguments, the controller's unit file, the logs and sb's pid
/// file, all in one temporary directory.
struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new(script: &str) -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp dir");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        let program = bin.join("systemctl");
        sb_cli_core::testing::write_program(
            &program,
            format!(
                "#!/bin/sh\n[ \"$1 $2\" = 'is-active {UNIT}' ] || exit 9\n: > \"$(dirname \"$0\")/../ran\"\n{script}\n"
            ),
        );
        std::fs::write(dir.path().join("unit.service"), "").expect("unit");
        std::fs::create_dir(dir.path().join("logs")).expect("logs");
        Self { dir }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `timeout`'s and `script`'s stderr (their refusals; the terminal's
    /// transcript is script's stdout, the pipe [`signal_and_read`] reads).
    fn script_output(&self) -> ChildOutput {
        ChildOutput::new(self.dir.path(), "script")
    }

    /// `sb <args>` on a terminal, its controller `url`, started from the
    /// terminal's shell as a user starts it; returns the running `script`
    /// and sb's pid once it is known.
    fn start(&self, url: &str, args: &str) -> (KillOnDrop, i32) {
        let program = common::sb().get_program().to_string_lossy().into_owned();
        let pid_file = self.file("sb.pid");
        let shell = format!(
            "stty cols 110 rows 30; \
             sh -c 'echo $$ > \"$1\"; exec \"$0\" {args}' '{program}' '{}'; \
             echo EXIT=$?; stty -a",
            pid_file.display()
        );
        let mut cmd = Command::new("timeout");
        common::apply_sb_env(&mut cmd);
        cmd.args(["30", "script", "-qec", &shell, "/dev/null"])
            .env("TERM", "xterm-256color")
            .env("SB_LOG_DIR", self.file("logs"))
            .env("SB_DOCKER_CONTROLLER_URL", url)
            .env("SB_DOCKER_CONTROLLER_UNIT", self.file("unit.service"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.file("bin").display()),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(self.script_output().stderr());
        let mut child = KillOnDrop(cmd.spawn().expect("run script"), None);
        let pid = wait_for(|| {
            std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|text| text.trim().parse::<i32>().ok())
        })
        .unwrap_or_else(|| panic!("sb's pid\n{}", self.script_output()));
        child.1 = Some(pid);
        (child, pid)
    }
}

/// Send `signal` to `pid`, time sb's own end, and read the terminal to its
/// end (script closes its output when the shell is done); the text and
/// how long sb took.
fn signal_and_read(
    world: &World,
    child: &mut KillOnDrop,
    pid: i32,
    signal: Signal,
) -> (String, Duration) {
    kill_process(Pid::from_raw(pid).expect("pid"), signal).expect("kill");
    let sent = Instant::now();
    wait_for(|| gone(pid).then_some(()))
        .unwrap_or_else(|| panic!("sb ended\n{}", world.script_output()));
    let took = sent.elapsed();
    let mut text = String::new();
    child
        .0
        .stdout
        .take()
        .expect("script's output")
        .read_to_string(&mut text)
        .expect("read script's output");
    // sb has exited and been reaped: its pid may be reused.
    child.1 = None;
    (text, took)
}

/// The run's common endings: the code, the terminal put back, and the
/// interrupted rows given.
fn assert_interrupted(
    world: &World,
    text: &str,
    code: i32,
    (took, bound): (Duration, Duration),
    rows: &[&str],
) {
    let output = world.script_output();
    assert!(
        took < bound,
        "ended {took:?} after the signal, past {bound:?}\n{text}\n{output}"
    );
    assert_eq!(exit_code(text), Some(code), "{text}\n{output}");
    let plain = console::strip_ansi_codes(text);
    for label in rows {
        let row = last_row(&plain, &format!("✗ {label}"));
        assert!(
            row.is_some_and(|r| r.contains("interrupted")),
            "{label}: {row:?}\n{text}\n{output}"
        );
    }
    assert!(echo_restored(text), "{text}\n{output}");
    assert!(cursor_hidden_then_shown(text), "{text}\n{output}");
}

/// SIGINT and SIGTERM while sb waits between polls: the wait and its
/// parent interrupted, decision 5's notice, 130 and 143, the terminal put
/// back, no poll after the signal.
#[test]
fn a_signal_mid_wait_interrupts_with_the_notice() {
    if !root_gate::requested() {
        return;
    }
    for (signal, code) in [(Signal::INT, 130), (Signal::TERM, 143)] {
        let world = World::new("echo active");
        let fake = FakeController::start().expect("fake");
        fake.script("/start", Answer::ok(JOB));
        fake.script("/job_status/job-1", Answer::ok(r#"{"status":"running"}"#));
        // Timed before the run, so the timing doesn't delay the signal.
        let bound = ends_within();
        let (mut child, pid) = world.start(fake.url(), "docker start");
        wait_for(|| (fake.seen().len() >= 2).then_some(())).expect("the first poll");
        // Into the 5 s sleep between polls.
        std::thread::sleep(Duration::from_millis(50));
        let (text, took) = signal_and_read(&world, &mut child, pid, signal);
        assert!(world.file("ran").exists(), "the stand-in ran");
        assert_interrupted(
            &world,
            &text,
            code,
            (took, bound),
            &["Starting Docker containers", "Waiting for Docker start job"],
        );
        let plain = console::strip_ansi_codes(&text);
        assert!(
            plain.contains(
                "the controller may still be starting containers; sb docker ps shows where they are"
            ),
            "{signal:?}: {text}\n{}",
            world.script_output()
        );
        // An extra poll on the way out would show here.
        assert_eq!(fake.seen().len(), 2, "{signal:?}: no poll after it");
    }
}

/// `--json` (docker spec, `--json`; cli-core spec): SIGTERM while sb
/// waits on a job it asked for writes nothing to stdout, and sb dies by
/// the signal as without the flag. Piped, so stdout is read apart from
/// the steps on stderr.
#[test]
fn a_signal_mid_wait_leaves_json_stdout_empty() {
    use std::os::unix::process::ExitStatusExt as _;
    if !root_gate::requested() {
        return;
    }
    let world = World::new("echo active");
    let fake = FakeController::start().expect("fake");
    fake.script("/stop", Answer::ok(JOB));
    fake.script("/job_status/job-1", Answer::ok(r#"{"status":"running"}"#));
    let output = ChildOutput::new(world.dir.path(), "sb");
    let mut cmd = common::sb();
    cmd.args(["docker", "restart", "--json"])
        .env("SB_LOG_DIR", world.file("logs"))
        .env("SB_DOCKER_CONTROLLER_URL", fake.url())
        .env("SB_DOCKER_CONTROLLER_UNIT", world.file("unit.service"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", world.file("bin").display()),
        )
        .stdin(Stdio::null());
    output.attach(&mut cmd);
    let child = cmd.spawn().expect("run sb");
    let pid = i32::try_from(child.id()).expect("pid");
    let mut child = KillOnDrop(child, Some(pid));
    // The restart's stop was asked for and polled once: into the wait.
    wait_for(|| (fake.seen().len() >= 2).then_some(())).expect("the first poll");
    std::thread::sleep(Duration::from_millis(50));
    kill_process(Pid::from_raw(pid).expect("pid"), Signal::TERM).expect("kill");
    let status = child.0.wait().expect("wait for sb");
    child.1 = None;
    assert_eq!(status.signal(), Some(15), "{status:?}\n{output}");
    assert_eq!(output.stdout_text(), "", "{output}");
    assert!(
        output
            .stderr_text()
            .contains("the controller may still be stopping containers"),
        "{output}"
    );
}

/// SIGINT and SIGTERM while the controller holds the request's answer:
/// the request interrupted with the notice ("stopping" for a stop), 130
/// and 143.
#[test]
fn a_signal_during_the_request_interrupts_with_the_notice() {
    if !root_gate::requested() {
        return;
    }
    for (signal, code) in [(Signal::INT, 130), (Signal::TERM, 143)] {
        let world = World::new("echo active");
        let fake = FakeController::start().expect("fake");
        fake.script("/stop", Answer::ok(JOB).after(Duration::from_secs(30)));
        // Timed before the run, so the timing doesn't delay the signal.
        let bound = ends_within();
        let (mut child, pid) = world.start(fake.url(), "docker stop");
        wait_for(|| (!fake.seen().is_empty()).then_some(())).expect("the request");
        let (text, took) = signal_and_read(&world, &mut child, pid, signal);
        assert!(world.file("ran").exists(), "the stand-in ran");
        assert_interrupted(
            &world,
            &text,
            code,
            (took, bound),
            &["Stopping Docker containers", "Requesting Docker stop job"],
        );
        let plain = console::strip_ansi_codes(&text);
        assert!(
            plain.contains(
                "the controller may still be stopping containers; sb docker ps shows where they are"
            ),
            "{signal:?}: {text}\n{}",
            world.script_output()
        );
    }
}

/// SIGINT and SIGTERM while a stand-in `systemctl` runs: the check
/// interrupted, the stand-in stopped by exec (not left behind), no "not
/// running" and no notice, 130 and 143; nothing asked of the controller.
#[test]
fn a_signal_during_the_check_interrupts_without_a_notice() {
    if !root_gate::requested() {
        return;
    }
    for (signal, code) in [(Signal::INT, 130), (Signal::TERM, 143)] {
        let world = World::new("echo $$ > \"$(dirname \"$0\")/../systemctl.pid\"; exec sleep 30");
        let fake = FakeController::start().expect("fake");
        // Timed before the run, so the timing doesn't delay the signal.
        let bound = ends_within();
        let (mut child, pid) = world.start(fake.url(), "docker restart");
        let pid_file = world.file("systemctl.pid");
        let stand_in = StandIn(
            wait_for(|| {
                std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|text| text.trim().parse().ok())
            })
            .expect("systemctl running"),
        );
        let (text, took) = signal_and_read(&world, &mut child, pid, signal);
        assert_interrupted(
            &world,
            &text,
            code,
            (took, bound),
            &[
                "Restarting Docker containers",
                "Checking Docker controller service",
            ],
        );
        assert!(
            wait_for(|| gone(stand_in.0).then_some(())).is_some(),
            "{signal:?}: the stand-in was left running"
        );
        let plain = console::strip_ansi_codes(&text);
        assert!(
            !plain.contains("not running"),
            "{signal:?}: {text}\n{}",
            world.script_output()
        );
        assert!(
            !plain.contains("may still be"),
            "{signal:?}: {text}\n{}",
            world.script_output()
        );
        assert_eq!(fake.seen().len(), 0);
    }
}

/// A second signal while a stand-in `systemctl` ignores SIGTERM (exec's
/// grace would hold it 5 s): cli-core's forced exit runs exec's hook,
/// which SIGKILLs its group at once; sb ends well inside the grace and no
/// stand-in is left.
#[test]
fn a_second_signal_kills_a_stuck_systemctl() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new(
        "trap '' TERM INT; echo $$ > \"$(dirname \"$0\")/../systemctl.pid\"; exec sleep 30",
    );
    let fake = FakeController::start().expect("fake");
    let (mut child, pid) = world.start(fake.url(), "docker start");
    let pid_file = world.file("systemctl.pid");
    let stand_in = StandIn(
        wait_for(|| {
            std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
        })
        .expect("systemctl running"),
    );
    let stuck = stand_in.0;
    let bound = ends_within();
    kill_process(Pid::from_raw(pid).expect("pid"), Signal::INT).expect("first signal");
    // The second signal only once sb has read the first, so the two can't
    // be read as one (signal-hook collates a signal delivered twice before
    // it is read into one; signal-hook 0.4.5's docs, "collate"): exec's
    // SIGTERM to the stand-in's group, which follows sb's decision on the
    // first, is in the run log (sb's DEBUG records, which it keeps).
    let log = world.file("logs").join("sb.log");
    wait_for(|| {
        std::fs::read_to_string(&log)
            .is_ok_and(|log| log.contains("SIGTERM to the child's group"))
            .then_some(())
    })
    .unwrap_or_else(|| {
        panic!(
            "no SIGTERM to the stand-in after the first signal\n{}\n{}",
            std::fs::read_to_string(&log).unwrap_or_default(),
            world.script_output()
        )
    });
    // The stand-in ignores it: still there.
    assert!(!gone(stuck), "ignores SIGTERM");
    let (text, took) = signal_and_read(&world, &mut child, pid, Signal::INT);
    assert!(
        took < bound,
        "ended {took:?} after the second signal, past {bound:?}\n{text}\n{}",
        world.script_output()
    );
    assert!(
        wait_for(|| gone(stuck).then_some(())).is_some(),
        "the stand-in was left running\n{text}\n{}",
        world.script_output()
    );
    assert!(echo_restored(&text), "{text}\n{}", world.script_output());
    assert!(
        cursor_hidden_then_shown(&text),
        "{text}\n{}",
        world.script_output()
    );
    // Ended by the first signal (cli-core's forced exit; exec decision 7).
    assert_eq!(
        exit_code(&text),
        Some(130),
        "{text}\n{}",
        world.script_output()
    );
}
