//! `sb fact` through the binary (tui spec, "Editors", `sb fact`; module
//! build M54): the refusal without a terminal, the open errors before
//! the screen, the page on a PTY over fixture fact files, `q` and Ctrl-C,
//! an edit saved, and the run log without a fact's value; `sb fact get`
//! and `sb fact list` (tui spec, "`sb fact get` and `sb fact list`"):
//! every exit case, the exact bytes to a pipe, a terminal's escaping,
//! `--json`, `$(…)`, no lock and no value in the run log. Every test has its own Saltbox
//! root, whose inventory points `server_appdata_path` at its own facts
//! directory; none reads a real one.

use crate::common;
use crate::root_gate;

use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, SlavePty, native_pty_system};
use sb_tui::testing::EXIT_DRAIN_VAR;

/// A known secret in the fixture: never in the run log.
const SECRET: &str = "not-a-real-password";

/// A test's world: a Saltbox root whose inventory names `appdata`, the
/// facts directory under it, and a log directory.
struct World {
    dir: tempfile::TempDir,
}

impl World {
    /// A world with proto-facts' synthetic apps.
    fn new() -> Self {
        let world = Self::empty();
        std::fs::create_dir(world.facts()).expect("facts");
        world.write(
            "homepage.ini",
            "[homepage]\ntitle = Home\nmotd = first line\n\tsecond line\n",
        );
        world.write(
            "komodo.ini",
            &format!("# Synthetic.\n[komodo]\ndatabase_password = {SECRET}\n"),
        );
        world.write(
            "plex.ini",
            "[plex]\nclaim_token = claim-FAKE0\n\n[plex2]\nclaim_token = claim-FAKE1\n",
        );
        world
    }

    /// A world with no facts directory.
    fn empty() -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp dir");
        let inventory = dir.path().join("saltbox/inventories/host_vars");
        std::fs::create_dir_all(&inventory).expect("inventory");
        std::fs::create_dir(dir.path().join("appdata")).expect("appdata");
        std::fs::create_dir(dir.path().join("logs")).expect("logs");
        std::fs::write(
            inventory.join("localhost.yml"),
            format!(
                "server_appdata_path: {}\n",
                dir.path().join("appdata").display()
            ),
        )
        .expect("inventory");
        Self { dir }
    }

    fn facts(&self) -> PathBuf {
        self.dir.path().join("appdata/saltbox")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.facts().join(name), text).expect("fact file");
    }

    fn logs(&self) -> PathBuf {
        self.dir.path().join("logs")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.logs().join("sb.log")).unwrap_or_default()
    }

    /// `sb fact` in this world.
    fn sb(&self) -> Command {
        let mut cmd = common::sb();
        cmd.arg("fact")
            .env("SB_SALTBOX_DIR", self.dir.path().join("saltbox"))
            .env("SB_LOG_DIR", self.logs());
        cmd
    }
}

/// How long a PTY test waits for the screen or for sb to exit.
const WAIT: Duration = Duration::from_secs(20);

/// `sb fact` on a PTY of 100×30 (portable-pty), its screen parsed through
/// vt100 as it arrives. Why not edit.rs's or `logs_pty`'s harness: each
/// is its own test crate's, with that crate's world (as edit.rs says).
struct Pty {
    child: Box<dyn Child + Send + Sync>,
    _master: Box<dyn MasterPty + Send>,
    _slave: Box<dyn SlavePty + Send>,
    writer: Box<dyn Write + Send>,
    output: mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
    /// Whether the alternate screen was ever entered.
    drew: bool,
    /// Every byte sb wrote to the terminal.
    raw: Vec<u8>,
}

impl Pty {
    fn spawn(world: &World) -> Self {
        Self::spawn_with(world, None)
    }

    /// [`Pty::spawn`] with sb started by `/bin/sh` as `exec sb fact
    /// <redirect>`, so one of its streams is something other than the PTY.
    fn spawn_with(world: &World, redirect: Option<&str>) -> Self {
        Self::spawn_args(world, redirect, &[])
    }

    /// [`Pty::spawn_with`] with `args` after `sb fact`.
    fn spawn_args(world: &World, redirect: Option<&str>, args: &[&str]) -> Self {
        Self::spawn_env(world, redirect, args, &[])
    }

    /// [`Pty::spawn_args`] with `env` added to sb's environment.
    fn spawn_env(
        world: &World,
        redirect: Option<&str>,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("pty");
        // The environment `common::sb()` gave it (`common::apply_sb_env(..)`)
        // and the world's, read back from that `Command`.
        let base = world.sb();
        let mut cmd = match redirect {
            None => CommandBuilder::new(base.get_program()),
            Some(redirect) => {
                let mut sh = CommandBuilder::new("/bin/sh");
                sh.args(["-c", &format!("exec \"$0\" \"$@\" {redirect}")]);
                sh.arg(base.get_program());
                sh
            }
        };
        cmd.args(base.get_args());
        cmd.args(args);
        // In the test's working directory, where a std `Command` starts its
        // child: portable-pty starts it in `$HOME` unless given one
        // (`CommandBuilder::cwd`, the fallback in `as_command`:
        // <https://docs.rs/crate/portable-pty/0.9.0/source/src/cmdbuilder.rs>).
        cmd.cwd(std::env::current_dir().expect("cwd"));
        for (key, value) in base.get_envs() {
            match value {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("NO_COLOR", "1");
        for (key, value) in env {
            cmd.env(key, value);
        }
        let child = pair.slave.spawn_command(cmd).expect("spawn");
        let mut reader = pair.master.try_clone_reader().expect("reader");
        let writer = pair.master.take_writer().expect("writer");
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            _master: pair.master,
            _slave: pair.slave,
            writer,
            output,
            parser: vt100::Parser::new(
                std::num::NonZeroU16::new(30).expect("30 rows"),
                std::num::NonZeroU16::new(100).expect("100 columns"),
                0,
            ),
            drew: false,
            raw: Vec::new(),
        }
    }

    fn process(&mut self, bytes: &[u8]) {
        self.raw.extend_from_slice(bytes);
        self.parser.process(bytes);
        self.drew |= self.parser.screen().alternate_screen();
    }

    fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).expect("write");
        self.writer.flush().expect("flush");
    }

    fn contents(&self) -> String {
        self.parser.screen().contents()
    }

    /// Wait until the screen shows `text`; false at the timeout.
    fn showing(&mut self, text: &str) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            if self.contents().contains(text) {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            match self.output.recv_timeout(left) {
                Ok(bytes) => self.process(&bytes),
                Err(_) => return self.contents().contains(text),
            }
        }
    }

    /// Wait until the screen is `done`; false at the timeout.
    fn wait_screen(&mut self, done: impl Fn(&vt100::Screen) -> bool) -> bool {
        let deadline = Instant::now() + WAIT;
        while !done(self.parser.screen()) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            match self.output.recv_timeout(left) {
                Ok(bytes) => self.process(&bytes),
                Err(_) => return done(self.parser.screen()),
            }
        }
        true
    }

    /// Take the output already here, without waiting.
    fn take_now(&mut self) {
        while let Ok(bytes) = self.output.try_recv() {
            self.process(&bytes);
        }
    }

    /// Wait for sb to exit, reading its output meanwhile.
    fn exit(&mut self) -> portable_pty::ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                while let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(200)) {
                    self.process(&bytes);
                }
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "sb didn't exit:\n{}",
                self.contents()
            );
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(10)) {
                self.process(&bytes);
            }
        }
    }

    /// The terminal is restored: no alternate screen or mouse capture
    /// left, the cursor shown.
    fn assert_restored(&self) {
        let screen = self.parser.screen();
        assert!(!screen.alternate_screen(), "{}", self.contents());
        assert_eq!(screen.mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        assert!(!screen.bracketed_paste(), "{}", self.contents());
        assert!(!screen.hide_cursor(), "{}", self.contents());
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Without a terminal on stdin and stdout, sb fact refuses before it opens
/// anything: no editor lock is created.
#[test]
fn without_a_terminal_it_refuses_before_opening_anything() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let output = world.sb().output().expect("run sb");
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("sb fact requires an interactive terminal for input and output"),
        "{stderr}"
    );
    assert!(!world.facts().join(".fact-editor.lock").exists());
}

/// Both stdin and stdout must be terminals: either one redirected away
/// from the PTY refuses, before anything is opened.
#[test]
fn with_only_one_stream_on_a_terminal_it_refuses() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let out = world.dir.path().join("out");
    for redirect in [format!("> '{}'", out.display()), "< /dev/null".to_owned()] {
        let mut pty = Pty::spawn_with(&world, Some(&redirect));
        let status = pty.exit();
        assert_eq!(status.exit_code(), 1, "{redirect}: {}", pty.contents());
        let shown = format!(
            "{}{}",
            pty.contents(),
            std::fs::read_to_string(&out).unwrap_or_default()
        );
        assert!(
            shown.contains("sb fact requires an interactive terminal for input and output"),
            "{redirect}: {shown}"
        );
        assert!(!pty.drew, "{redirect}: the screen was drawn");
        assert!(
            !world.facts().join(".fact-editor.lock").exists(),
            "{redirect}"
        );
    }
}

/// SIGTERM on the page: the terminal restored, sb ends by the signal (143
/// to a shell).
#[test]
fn sigterm_restores_the_terminal() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Saltbox settings"), "{}", pty.contents());
    let pid = pty
        .child
        .process_id()
        .and_then(|pid| rustix::process::Pid::from_raw(i32::try_from(pid).ok()?))
        .expect("sb's pid");
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).expect("kill");
    let status = pty.exit();
    assert_eq!(
        status.signal(),
        Some("Terminated"),
        "{status:?}\n{}",
        pty.contents()
    );
    pty.assert_restored();
}

/// `sb fact --help` is sb-go's text with the changes panel's sentence
/// (tui spec, difference 28).
#[test]
fn the_help_is_sb_go_s_with_the_changes_panel() {
    let output = common::sb()
        .args(["fact", "--help"])
        .output()
        .expect("run sb");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    for line in [
        "Interactively browse and edit existing Saltbox configuration facts.",
        "Changes are listed in the changes panel until you save. Requires an interactive terminal.",
        "Hold Shift while dragging for native",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!text.contains("staged for review"), "{text}");
}

/// An open error is sb's plain error block, exit 1, before the screen
/// draws.
fn assert_open_error(world: &World, cause: &str) {
    let mut pty = Pty::spawn(world);
    let status = pty.exit();
    assert_eq!(status.exit_code(), 1, "{}", pty.contents());
    assert!(
        pty.contents()
            .contains(&format!("open fact editor: {cause}")),
        "{}",
        pty.contents()
    );
    assert!(!pty.drew, "the screen was drawn");
    pty.assert_restored();
}

#[test]
fn a_missing_facts_directory_fails_the_open() {
    if !root_gate::requested() {
        return;
    }
    assert_open_error(
        &World::empty(),
        "facts directory must be an existing directory without symlinks",
    );
}

/// A file that doesn't parse fails the open, naming it.
#[test]
fn a_broken_fact_file_fails_the_open_naming_it() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    world.write("sonarr.ini", "[sonarr]\nport = 1\rx\n");
    assert_open_error(&world, "catalog sonarr:");
}

/// Another fact editor (sb's or sb-go's: the same lock) holds the
/// directory.
#[test]
fn a_second_editor_is_refused() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let lock = std::fs::File::create(world.facts().join(".fact-editor.lock")).expect("lock");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).expect("flock");
    assert_open_error(&world, "another fact editor is active");
}

/// The page over the fixture: every app and its settings, the secret's
/// value as it is (the maintainer, 2026-11-18); `q` quits with exit 0, the terminal restored and the editor
/// lock released.
#[test]
fn the_page_shows_the_facts_and_q_quits() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Saltbox settings"), "{}", pty.contents());
    assert!(pty.showing("claim_token"), "{}", pty.contents());
    let page = pty.contents();
    for text in [
        "▾ Homepage",
        "motd",
        "first line …",
        "▾ Komodo",
        "database_password",
        SECRET,
        "▾ Plex",
        "plex2",
        "Unsaved changes (0)",
        "Quit (q)",
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    assert!(!page.contains('•'), "{page}");
    pty.send(b"q");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 0, "{}", pty.contents());
    pty.assert_restored();
    // The page was on the alternate screen and left nothing on the normal
    // one, so no blank line is added (cli-core spec, "The blank line at
    // the end"): the cursor is where it started.
    assert_eq!(pty.contents().trim(), "", "{}", pty.contents());
    assert_eq!(pty.parser.screen().cursor_position(), (0, 0));
    // The lock is free again: a second session could take it.
    let lock = std::fs::File::open(world.facts().join(".fact-editor.lock")).expect("lock");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .expect("the editor lock released");
}

/// Ctrl-C on the page: exit 130, quietly, the terminal restored.
#[test]
fn ctrl_c_exits_130() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Saltbox settings"), "{}", pty.contents());
    pty.send(b"\x03");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 130, "{}", pty.contents());
    pty.assert_restored();
}

/// The secret on the page: the screen shows it, the run log never holds
/// it, and `c` does nothing (Copy is gone, tui spec decision 47).
#[test]
fn a_shown_secret_never_reaches_the_run_log() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("database_password"), "{}", pty.contents());
    // Homepage's heading and two settings, Komodo's heading, then its
    // password.
    pty.send(b"jjjj");
    assert!(pty.showing(SECRET), "{}", pty.contents());
    // `c`, then the overlay, which shows once `c` has been read: no OSC
    // 52 was written.
    pty.send(b"c?");
    assert!(pty.showing("Keys: fact editor"), "{}", pty.contents());
    assert!(
        !pty.raw.windows(4).any(|w| w == b"\x1b]52"),
        "{}",
        pty.contents()
    );
    // `q` closes the overlay, then quits.
    pty.send(b"qq");
    assert_eq!(pty.exit().exit_code(), 0, "{}", pty.contents());
    let log = world.log();
    assert!(log.contains("fact editor opened"), "{log}");
    assert!(!log.contains(SECRET), "{log}");
}

/// An edit saved through the binary: the file holds the new value, its
/// other lines as they were, and the run log names the change, never the
/// value (M55).
#[test]
fn an_edit_is_saved_to_the_file() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Homepage"), "{}", pty.contents());
    // Homepage's heading, motd, then title.
    pty.send(b"jj");
    pty.send(b"e");
    assert!(pty.showing("Edit title"), "{}", pty.contents());
    pty.send(b"\x7f\x7f\x7f\x7fAway");
    pty.send(b"\r");
    assert!(pty.showing("Away  changed"), "{}", pty.contents());
    pty.send(b"s");
    assert!(pty.showing("Save 1 change"), "{}", pty.contents());
    pty.send(b"y");
    assert!(pty.showing("homepage: saved"), "{}", pty.contents());
    pty.send(b"\r");
    pty.send(b"q");
    assert_eq!(pty.exit().exit_code(), 0, "{}", pty.contents());
    pty.assert_restored();
    assert_eq!(
        std::fs::read_to_string(world.facts().join("homepage.ini")).expect("file"),
        "[homepage]\ntitle = Away\nmotd = first line\n\tsecond line\n"
    );
    let log = world.log();
    assert!(log.contains("change staged"), "{log}");
    assert!(
        log.contains("outcome=\"applied\"") || log.contains("outcome=applied"),
        "{log}"
    );
    // Without the paths under the test's own directory, whose random name
    // can hold the value.
    let logged = log.replace(&world.dir.path().display().to_string(), "<dir>");
    assert!(!logged.contains("Away"), "{log}");
}

/// The facts directory follows the inventory's `server_appdata_path`.
#[test]
fn the_facts_directory_is_under_the_inventory_s_appdata() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Homepage"), "{}", pty.contents());
    // The editor lock is in that directory while the page shows.
    assert!(Path::new(&world.facts().join(".fact-editor.lock")).exists());
    pty.send(b"q");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 0, "{status:?}\n{}", pty.contents());
}

/// An SGR mouse report: a left press and release at `column`, `row`
/// (1-based), as a terminal sends them with capture on.
fn left_click(column: u16, row: u16) -> Vec<u8> {
    format!("\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m").into_bytes()
}

/// The smoke test (tui spec, editors, Testing Strategy, "PTY smoke"):
/// open, search, a click, an edit, the save and `q` against fixtures; the
/// file holds the intended bytes, and mouse reports sent while the screen
/// leaves never reach the shell. The test build's exit drain is stretched
/// to 2 s (sb-tui's `testing::EXIT_DRAIN_VAR`), so the reports are sent
/// while sb still leaves, on a loaded host too; the drain's order and
/// its 150 ms are sb-tui's own tests.
#[test]
fn the_smoke_test_searches_edits_saves_and_quits() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn_env(&world, None, &[], &[(EXIT_DRAIN_VAR, "2000")]);
    assert!(pty.showing("Homepage"), "{}", pty.contents());
    // Search for the title, take the keys back, then click its row
    // (the list's first row is the screen's fourth: the search box
    // takes three) and click again to edit it.
    pty.send(b"/titl\r");
    assert!(pty.showing("Search  titl"), "{}", pty.contents());
    let click = left_click(10, 5);
    pty.send(&click);
    pty.send(&click);
    assert!(pty.showing("Edit title"), "{}", pty.contents());
    pty.send(b"\x7f\x7f\x7f\x7fAway\r");
    assert!(pty.showing("Away  changed"), "{}", pty.contents());
    pty.send(b"sy");
    assert!(pty.showing("homepage: saved"), "{}", pty.contents());
    pty.send(b"\rq");
    assert!(
        pty.wait_screen(|s| s.mouse_protocol_mode() == vt100::MouseProtocolMode::None),
        "{}",
        pty.contents()
    );
    for after in [0, 10, 20] {
        std::thread::sleep(Duration::from_millis(after));
        pty.send(b"\x1b[<35;10;5M");
    }
    pty.take_now();
    assert!(
        pty.parser.screen().alternate_screen(),
        "sb left within the stretched drain, before the reports were sent\n{}",
        pty.contents()
    );
    assert_eq!(pty.exit().exit_code(), 0, "{}", pty.contents());
    pty.assert_restored();
    assert_eq!(
        std::fs::read_to_string(world.facts().join("homepage.ini")).expect("file"),
        "[homepage]\ntitle = Away\nmotd = first line\n\tsecond line\n"
    );
    // Back in cooked mode the terminal would echo them.
    assert!(!pty.contents().contains("<35;10;5M"), "{}", pty.contents());
    // The stretched drain was the one run: it took its 2 s.
    let log = world.log();
    assert!(
        exit_drain_millis(&log).is_some_and(|ms| ms >= 2000),
        "the exit drain wasn't the stretched one\n{log}"
    );
}

/// The run log's exit drain record's `millis=`: how long the screen's exit
/// drain took (sb-tui's `exit drain` records, either path).
fn exit_drain_millis(log: &str) -> Option<u64> {
    log.lines()
        .filter(|line| line.contains(": exit drain"))
        .find_map(|line| {
            line.split("millis=")
                .nth(1)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
}

/// A paste through the terminal (bracketed paste) into the edit box: its
/// newline doesn't stage the value, and the `q` after it isn't a key.
#[test]
fn a_bracketed_paste_goes_into_the_edit_box_whole() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn(&world);
    assert!(pty.showing("Homepage"), "{}", pty.contents());
    assert!(pty.parser.screen().bracketed_paste());
    // Homepage's heading, motd, then title.
    pty.send(b"jje");
    assert!(pty.showing("Edit title"), "{}", pty.contents());
    pty.send(b"\x1b[200~-a\nq\x1b[201~");
    assert!(pty.showing("Home-a"), "{}", pty.contents());
    pty.send(b"\r");
    assert!(pty.showing("Home-a …  changed"), "{}", pty.contents());
    pty.send(b"q");
    assert!(
        pty.showing("You have 1 unsaved change"),
        "{}",
        pty.contents()
    );
    pty.send(b"d");
    assert_eq!(pty.exit().exit_code(), 0, "{}", pty.contents());
    pty.assert_restored();
}

/// `sb fact <args>` in `world`, its output.
fn run(world: &World, args: &[&str]) -> std::process::Output {
    world.sb().args(args).output().expect("run sb")
}

/// A run that found its fact: exit 0, `stdout` exactly, nothing on stderr.
fn assert_prints(world: &World, args: &[&str], stdout: &[u8]) {
    let output = run(world, args);
    assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    assert_eq!(output.stdout, stdout, "{args:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
}

/// `get` to a pipe: the value alone and a newline, exactly, in the three-
/// and the two-word form, a multi-line value joined by newlines, and a
/// value's control characters as they are.
#[test]
fn get_prints_the_exact_value_to_a_pipe() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    world.write("esc.ini", "[esc]\nv = a\x1b]0;t\x07b \u{9b}2J\n");
    let secret = format!("{SECRET}\n");
    assert_prints(
        &world,
        &["get", "komodo", "komodo", "database_password"],
        secret.as_bytes(),
    );
    assert_prints(
        &world,
        &["get", "komodo", "database_password"],
        secret.as_bytes(),
    );
    assert_prints(
        &world,
        &["get", "homepage", "homepage", "motd"],
        b"first line\nsecond line\n",
    );
    assert_prints(
        &world,
        &["get", "plex", "plex2", "claim_token"],
        b"claim-FAKE1\n",
    );
    assert_prints(
        &world,
        &["get", "esc", "v"],
        "a\x1b]0;t\x07b \u{9b}2J\n".as_bytes(),
    );
}

/// `--json`: the names and the value on one line, lossless, every control
/// character escaped.
#[test]
fn get_json_is_one_lossless_line() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    world.write("esc.ini", "[esc]\nv = a\x1b]0;t\x07b\n");
    assert_prints(
        &world,
        &["get", "homepage", "motd", "--json"],
        b"{\"schema\":1,\"app\":\"homepage\",\"instance\":\"homepage\",\"key\":\"motd\",\"value\":\"first line\\nsecond line\"}\n",
    );
    assert_prints(
        &world,
        &["get", "--json", "esc", "esc", "v"],
        b"{\"schema\":1,\"app\":\"esc\",\"instance\":\"esc\",\"key\":\"v\",\"value\":\"a\\u001b]0;t\\u0007b\"}\n",
    );
}

/// `$(sb fact get …)` captures the value and nothing else.
#[test]
fn command_substitution_captures_only_the_value() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let base = world.sb();
    let mut sh = Command::new("/bin/sh");
    sh.args([
        "-c",
        "v=$(\"$0\" fact get komodo komodo database_password); printf '[%s]' \"$v\"",
    ])
    .arg(base.get_program());
    for (key, value) in base.get_envs() {
        match value {
            Some(value) => sh.env(key, value),
            None => sh.env_remove(key),
        };
    }
    let output = sh.output().expect("run sh");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("[{SECRET}]")
    );
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// To a terminal the value is drawn through term-ui's `DisplayText`: the
/// title sequence, the bell and the 8-bit CSI with its parameters never
/// reach the terminal, the text round them does.
#[test]
fn to_a_terminal_control_characters_are_left_out() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    world.write("esc.ini", "[esc]\nv = a\x1b]0;pwned\x07b\u{9b}2Jc\n");
    let mut pty = Pty::spawn_args(&world, None, &["get", "esc", "esc", "v"]);
    let status = pty.exit();
    assert_eq!(status.exit_code(), 0, "{}", pty.contents());
    let raw = String::from_utf8_lossy(&pty.raw).into_owned();
    assert!(raw.starts_with("abc\r\n"), "{raw:?}");
    assert!(!raw.contains("2J"), "{raw:?}");
    assert!(!raw.contains('\x1b'), "{raw:?}");
    assert!(!raw.contains('\x07'), "{raw:?}");
    assert!(!raw.contains('\u{9b}'), "{raw:?}");
    assert!(!raw.contains("pwned"), "{raw:?}");
}

/// Every miss exits 1 with its own text, names only: never the value.
#[test]
fn every_miss_exits_1_with_its_text() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    world.write("empty.ini", "[empty]\nk =\n");
    world.write("bare.ini", "[DEFAULT]\nk = v\n");
    let cases: &[(&[&str], &str)] = &[
        (
            &["get", "komodoo", "komodo", "database_password"],
            "no facts for app 'komodoo'; run sb fact list to see them",
        ),
        (&["get", "bare", "k"], "app 'bare' has no instances"),
        (
            &["get", "plex", "plex3", "claim_token"],
            "app 'plex' has no instance 'plex3'; instances: plex, plex2",
        ),
        (
            &["get", "plex", "claim_token"],
            "app 'plex' has 2 instances; name one: plex, plex2",
        ),
        (
            &["get", "komodo", "komodo", "database_pasword"],
            "komodo/komodo has no fact 'database_pasword'; facts: database_password",
        ),
        (&["get", "empty", "k"], "empty/empty k is empty"),
        (&["get", "empty", "k", "--json"], "empty/empty k is empty"),
        (
            &["get", "plex", "a\x1bb", "claim_token"],
            "app 'plex' has no instance 'a\\u{1b}b'",
        ),
        (
            &["list", "komodoo"],
            "no facts for app 'komodoo'; run sb fact list to see them",
        ),
        (
            &["list", "plex", "plex3"],
            "app 'plex' has no instance 'plex3'; instances: plex, plex2",
        ),
    ];
    for (args, text) in cases {
        let output = run(&world, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(text), "{args:?}: {stderr}");
        assert!(!stderr.contains(SECRET), "{args:?}: {stderr}");
    }
}

/// A missing, symlinked or unreadable store: exit 1 with the facts
/// layer's own text.
#[test]
fn a_missing_or_symlinked_store_is_refused() {
    if !root_gate::requested() {
        return;
    }
    let refused = |world: &World, args: &[&str], text: &str| {
        let output = run(world, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(text), "{args:?}: {stderr}");
    };
    let directory = "facts directory must be an existing directory without symlinks";
    let empty = World::empty();
    refused(&empty, &["get", "komodo", "database_password"], directory);
    refused(&empty, &["list"], directory);
    // The facts directory a symlink to a real one.
    let linked = World::empty();
    let real = linked.dir.path().join("real");
    std::fs::create_dir(&real).expect("real");
    std::fs::write(real.join("komodo.ini"), format!("[komodo]\nk = {SECRET}\n")).expect("file");
    std::os::unix::fs::symlink(&real, linked.facts()).expect("symlink");
    refused(&linked, &["get", "komodo", "k"], directory);
    refused(&linked, &["list"], directory);
    // One file a symlink.
    let world = World::new();
    std::os::unix::fs::symlink(
        world.facts().join("komodo.ini"),
        world.facts().join("link.ini"),
    )
    .expect("symlink");
    refused(
        &world,
        &["get", "link", "komodo", "database_password"],
        "catalog link: facts file link.ini must not be a symlink",
    );
    refused(
        &world,
        &["list"],
        "catalog link: facts file link.ini must not be a symlink",
    );
    // A file that doesn't parse, for list, naming it.
    let world = World::new();
    world.write("sonarr.ini", "[sonarr]\nport = 1\rx\n");
    refused(&world, &["list"], "catalog sonarr:");
    refused(&world, &["get", "sonarr", "port"], "catalog sonarr:");
}

/// Bad arguments are clap's usage error, exit 2.
#[test]
fn bad_arguments_exit_2() {
    let world = World::new();
    for args in [
        &["get"][..],
        &["get", "komodo"],
        &["get", "a", "b", "c", "d"],
        &["list", "a", "b", "c"],
        &["get", "--nope", "a", "b"],
    ] {
        let output = run(&world, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    }
}

/// `list`: `<app> <instance> <key>` lines, sorted, narrowed by the words
/// given; `--json` the same names; never a value.
#[test]
fn list_prints_the_names_sorted_and_never_a_value() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    assert_prints(
        &world,
        &["list"],
        b"homepage homepage motd\nhomepage homepage title\nkomodo komodo database_password\nplex plex claim_token\nplex plex2 claim_token\n",
    );
    assert_prints(
        &world,
        &["list", "plex"],
        b"plex plex claim_token\nplex plex2 claim_token\n",
    );
    assert_prints(
        &world,
        &["list", "plex", "plex2"],
        b"plex plex2 claim_token\n",
    );
    assert_prints(
        &world,
        &["list", "komodo", "--json"],
        b"{\"schema\":1,\"facts\":[{\"app\":\"komodo\",\"instance\":\"komodo\",\"key\":\"database_password\"}]}\n",
    );
    let output = run(&world, &["list", "--json"]);
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains(SECRET),
        "{output:?}"
    );
}

/// The editor's lock held (an open `sb fact`, sb's or sb-go's) and
/// Saltbox's role lock held: get and list still read, and take no lock.
#[test]
fn get_and_list_work_while_the_editor_is_open() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let editor = std::fs::File::create(world.facts().join(".fact-editor.lock")).expect("lock");
    rustix::fs::flock(&editor, rustix::fs::FlockOperation::LockExclusive).expect("flock");
    let role = std::fs::File::create(world.facts().join("komodo.ini.lock")).expect("lock");
    rustix::fs::flock(&role, rustix::fs::FlockOperation::LockExclusive).expect("flock");
    let secret = format!("{SECRET}\n");
    assert_prints(
        &world,
        &["get", "komodo", "database_password"],
        secret.as_bytes(),
    );
    let output = run(&world, &["list", "komodo"]);
    assert!(output.status.success(), "{output:?}");
}

/// The run log names the command, the app, instance and key and the
/// outcome, and never holds the value: found, as JSON, listed, missed.
#[test]
fn the_run_log_never_holds_the_value() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    // Found, as JSON, missed (a missing key is 1), listed.
    for (args, code) in [
        (&["get", "komodo", "komodo", "database_password"][..], 0),
        (&["get", "komodo", "database_password", "--json"], 0),
        (&["get", "komodo", "komodo", "nope"], 1),
        (&["list"], 0),
        (&["list", "komodo", "--json"], 0),
    ] {
        let output = run(&world, args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    }
    let log = world.log();
    for text in [
        "command=\"fact get\"",
        "command=\"fact list\"",
        "fact lookup app=komodo instance=komodo key=database_password",
        "fact found",
        "outcome=\"failed\"",
        "facts listed",
    ] {
        assert!(log.contains(text), "{text}: {log}");
    }
    assert!(!log.contains(SECRET), "{log}");
}

/// `list` to a terminal: each line through `DisplayText`, every line
/// ending in a newline, the last one too, with stderr elsewhere (cli-core
/// would end an open line on a terminal's stderr and hide it). The
/// dialect refuses control characters in names, so the lines are as
/// they are.
#[test]
fn list_to_a_terminal_ends_every_line() {
    if !root_gate::requested() {
        return;
    }
    let world = World::new();
    let mut pty = Pty::spawn_args(&world, Some("2>/dev/null"), &["list", "plex"]);
    assert_eq!(pty.exit().exit_code(), 0, "{}", pty.contents());
    let raw = String::from_utf8_lossy(&pty.raw).into_owned();
    assert_eq!(raw, "plex plex claim_token\r\nplex plex2 claim_token\r\n");
}
