//! `sb announcements` end to end (ops spec, Testing Strategy,
//! "`announcements`"): Saltbox's and Sandbox's own files in a temporary
//! directory, which is also the Saltbox root (Sandbox's checkout under the
//! appdata path its inventory names there), and the inline output on
//! stdout. The command takes no flags of its own (the maintainer,
//! 2026-11-17) and calls nothing new. Migrations are never listed, asked
//! about or run here (a stand-in `ansible-playbook` that would leave a
//! mark). Root runs (`SB_TEST_ROOT=1`): the command needs root; each piped
//! run has no controlling terminal (`setsid -w`). On a PTY ([`Pty`], as the
//! log screens' harness), the viewer opens and closes.

use crate::common;
use crate::conditions;
use crate::root_gate;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system};
use sb_python_env::testing::ROOT_VAR;

/// Saltbox's file: one old entry, two out of date order (one asking for a
/// migration, one with a code block), and one gated by a missing file
/// (`MISSING`, a path in the test's directory: [`Files::saltbox_file`]).
const SALTBOX: &str = "---\nannouncements:\n  - date: \"2026-01-10\"\n    title: \"Old news\"\n    \
                       message: |\n      Already seen.\n  - date: \"2026-03-02\"\n    \
                       title: \"Settings moved\"\n    migration:\n      required: true\n      \
                       tag: settings_move\n    message: |\n      ## Settings moved\n\n      \
                       Run the **migration** when asked.\n  - date: \"2026-02-14\"\n    \
                       title: \"New defaults\"\n    message: |\n      ### What changed\n\n      \
                       ```yaml\n      network: saltbox\n      ```\n  - date: \"2026-02-20\"\n    \
                       title: \"Gated\"\n    conditions:\n      - file: \"MISSING\"\n    \
                       message: Not shown.\n";

/// Saltbox's file with its one old entry.
const SALTBOX_ONE: &str = "---\nannouncements:\n  - date: \"2026-01-10\"\n    title: \"Old news\"\n    \
                           message: |\n      Already seen.\n";

/// Sandbox's file: one entry.
const SANDBOX: &str = "announcements:\n  - date: \"2026-04-01\"\n    title: \"Sandbox news\"\n    \
                       message: From the sandbox.\n";

/// A file that doesn't load.
const INVALID: &str = "announcements:\n  - title: [x]\n";

/// [`SALTBOX`] inline: every entry that applies, oldest first, each
/// headed with its repository.
const SALTBOX_SHOWN: &str = "# Saltbox Announcement - January 10, 2026\n\nAlready seen.\n\n\
                             # Saltbox Announcement - February 14, 2026\n\n### What changed\n\n\
                             ```yaml\nnetwork: saltbox\n```\n\n\
                             # Saltbox Announcement - March 2, 2026\n\n## Settings moved\n\n\
                             Run the migration when asked.\n";

const SALTBOX_ONE_SHOWN: &str = "# Saltbox Announcement - January 10, 2026\n\nAlready seen.\n";
const SANDBOX_SHOWN: &str = "# Sandbox Announcement - April 1, 2026\n\nFrom the sandbox.\n";

const TABLE_LINE: &str = "The following tags need to be run to handle migrations:";

struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        // The inventory puts the appdata path, and so Sandbox's checkout,
        // in the directory too: no run reads the host's.
        let inventory = dir.path().join("inventories/host_vars");
        std::fs::create_dir_all(&inventory).expect("inventory dir");
        std::fs::write(
            inventory.join("localhost.yml"),
            format!(
                "server_appdata_path: {}\n",
                dir.path().join("appdata").display()
            ),
        )
        .expect("inventory");
        // Saltbox's all.yml, which the role resolver checks first.
        let group = dir.path().join("inventories/group_vars");
        std::fs::create_dir_all(&group).expect("group_vars");
        std::fs::write(group.join("all.yml"), sb_ops::testing::SALTBOX_ALL_YML).expect("all.yml");
        // A playbook stand-in that would mark any run.
        let playbook = dir.path().join("ansible-playbook");
        sb_cli_core::testing::write_program(
            &playbook,
            format!("#!/bin/sh\ntouch '{}'\n", dir.path().join("ran").display()),
        );
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Saltbox's own file, at the Saltbox root; `MISSING` made a path in
    /// the directory that can't exist, so no file on the host decides the
    /// gated entry.
    fn saltbox_file(&self, text: &str) {
        let text = with_missing(self.dir.path(), text);
        std::fs::write(self.path("announcements.yml"), text).expect("saltbox file");
    }

    /// Sandbox's own file: `<appdata>/sandbox`, its checkout created.
    fn sandbox_file(&self, text: &str) {
        let checkout = self.path("appdata/sandbox");
        std::fs::create_dir_all(&checkout).expect("checkout");
        std::fs::write(checkout.join("announcements.yml"), text).expect("sandbox file");
    }

    /// `sb announcements <args>` with no controlling terminal, the
    /// stand-in as the playbook and on `PATH`, the run log in `logs` if
    /// given.
    fn run_logged(&self, args: &[&str], logs: Option<&Path>) -> Output {
        let logs: Vec<(&str, &Path)> = logs.into_iter().map(|dir| ("SB_LOG_DIR", dir)).collect();
        self.run_with(args, &logs)
    }

    /// `sb announcements <args>` as [`Files::run`], with `envs` set too.
    fn run_with(&self, args: &[&str], envs: &[(&str, &Path)]) -> Output {
        let sb = env!("CARGO_BIN_EXE_sb");
        let mut cmd = Command::new("setsid");
        common::apply_sb_env(&mut cmd);
        cmd.env("SB_ANSIBLE_PLAYBOOK", self.path("ansible-playbook"));
        cmd.env("SB_SALTBOX_DIR", self.dir.path());
        // sb's state directory (update's comparison records) under the
        // test's directory, never the host's /var/lib/sb.
        cmd.env(ROOT_VAR, self.dir.path());
        cmd.envs(envs.iter().copied());
        // Prepends the test's stand-in directory ahead of the inherited PATH.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs = vec![self.dir.path().to_path_buf()];
        dirs.extend(std::env::split_paths(&path));
        cmd.env("PATH", std::env::join_paths(dirs).expect("PATH"));
        cmd.arg("-w").arg(sb).arg("announcements").args(args);
        cmd.current_dir(self.dir.path());
        cmd.output().expect("run sb")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_logged(args, None)
    }

    /// The environment of a PTY run: the Saltbox root, and the stand-in
    /// as the playbook and first on `PATH`, as [`Files::run`] sets them.
    fn pty_envs(&self) -> Vec<(&'static str, String)> {
        // Prepends the test's stand-in directory ahead of the inherited PATH.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs = vec![self.dir.path().to_path_buf()];
        dirs.extend(std::env::split_paths(&path));
        vec![
            ("SB_SALTBOX_DIR", self.dir.path().display().to_string()),
            (ROOT_VAR, self.dir.path().display().to_string()),
            (
                "SB_ANSIBLE_PLAYBOOK",
                self.path("ansible-playbook").display().to_string(),
            ),
            (
                "PATH",
                std::env::join_paths(dirs)
                    .expect("PATH")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]
    }

    fn ran(&self) -> bool {
        self.path("ran").exists()
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn both(out: &Output) -> String {
    format!("stdout:\n{}\nstderr:\n{}", stdout(out), stderr(out))
}

/// Every entry that applies inline, oldest first, headed with its
/// repository; an entry asking for a migration is shown, but nothing is
/// listed, asked or run: migrations are `sb update`'s. Nothing is called
/// new.
#[test]
fn it_shows_every_entry_and_no_migrations() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX);
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    let shown = stdout(&out);
    assert_eq!(shown, SALTBOX_SHOWN);
    assert!(!shown.contains('\x1b'), "piped: no colour\n{shown}");
    let steps = stderr(&out);
    // The step counts what is shown: the three that apply.
    assert!(steps.contains("› 3 announcements"), "{steps}");
    assert!(steps.contains("Read announcements"), "{steps}");
    let lower = both(&out).to_lowercase();
    assert!(
        !lower.contains(" new ") && !lower.contains("new announcement"),
        "\"new\" is sb update's word: {lower}"
    );
    for text in [TABLE_LINE, "Run all migration tags?", "Would execute"] {
        assert!(!both(&out).contains(text), "{text}: {}", both(&out));
    }
    assert!(!files.ran(), "a playbook ran");
}

/// `--migrations` went with the migrations, and `--before`, `--after` and
/// `--repo` with the comparing and the narrowing (the maintainer,
/// 2026-11-17): each, long or short, is clap's unknown-argument error,
/// exit 2, before anything runs.
#[test]
fn it_takes_no_flags_of_its_own() {
    for args in [
        &["--migrations", "run"][..],
        &["--before", "x.yml"],
        &["-b", "x.yml"],
        &["--after", "x.yml"],
        &["-a", "x.yml"],
        &["--repo", "Saltbox"],
        &["-r", "Sandbox"],
    ] {
        let out = common::sb()
            .arg("announcements")
            .args(args)
            .arg("--color=never")
            .output()
            .expect("run sb");
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", both(&out));
        assert!(
            stderr(&out).contains(&format!("unexpected argument '{}'", args[0])),
            "{args:?}: {}",
            both(&out)
        );
    }
}

/// Nothing to show: no output on stdout, and the step says so.
#[test]
fn nothing_to_show_prints_nothing() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), "", "{}", both(&out));
    assert!(
        stderr(&out).contains("› No announcements"),
        "{}",
        both(&out)
    );
}

#[test]
fn colour_follows_the_choice() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX);
    let out = files.run(&["--color=always"]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    let shown = stdout(&out);
    assert!(shown.contains("\x1b["), "{shown}");
    assert!(
        !shown.contains("## Settings moved"),
        "markers hidden\n{shown}"
    );
    assert!(shown.contains("Settings moved"), "{shown}");
}

/// Shown in `sb --help` (the maintainer, 2026-11-15); its own help has no
/// flag of its own: not sb-go's `--before`, `--after`, `--repo` or `-v`,
/// and no `--migrations`; it says both repositories are shown, and never
/// "new".
#[test]
fn its_help_has_no_flags_of_its_own() {
    let out = common::sb()
        .args(["--help", "--color=never"])
        .output()
        .expect("run sb");
    assert!(
        stdout(&out).contains("Display announcements from announcement files"),
        "{}",
        both(&out)
    );
    let out = common::sb()
        .args(["announcements", "--help", "--color=never"])
        .output()
        .expect("run sb");
    let help = stdout(&out);
    for flag in ["--before", "--after", "--repo", "--verbose", "--migrations"] {
        assert!(!help.contains(flag), "{flag}: {help}");
    }
    assert!(
        help.contains("Display Saltbox's and Sandbox's announcements"),
        "{help}"
    );
    assert!(!help.contains("new"), "\"new\" is sb update's word: {help}");
}

/// `resolve` is hidden as `preview` and `check` are: not in
/// `announcements`' help; its own help names its arguments, and a role is
/// required (a usage error, exit 2).
#[test]
fn resolve_is_hidden_with_help_of_its_own() {
    let out = common::sb()
        .args(["announcements", "--help", "--color=never"])
        .output()
        .expect("run sb");
    assert!(!stdout(&out).contains("resolve"), "{}", both(&out));
    let out = common::sb()
        .args(["announcements", "resolve", "--help", "--color=never"])
        .output()
        .expect("run sb");
    let help = stdout(&out);
    for text in [
        "Show what sb resolves of roles' instances and locations",
        "sb announcements resolve <role>",
        "--repo     Whose roles they are, as an entry of that repository sees them (saltbox)",
        "--json     Print the answers as JSON",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
    let out = common::sb()
        .args(["announcements", "resolve"])
        .output()
        .expect("run sb");
    assert_eq!(out.status.code(), Some(2), "{}", both(&out));
}

/// `resolve` reads what the gate reads: a role's configured instances
/// and their locations as a table, an unknown role with its reason; with
/// `--json`, the same answers as one object (exit 0, unknown answers
/// included).
#[test]
fn resolve_answers_as_a_table_or_json() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let root = files.dir.path();
    let appdata = files.path("appdata");
    let put = |relative: &str, text: &str| {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    };
    put(
        "roles/sonarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    );
    put(
        "inventories/host_vars/localhost.yml",
        &format!(
            "server_appdata_path: \"{}\"\nsonarr_instances: [sonarr, sonarr-4k]\n\
             sonarr-4k_paths_location: /data/s4k\n",
            appdata.display()
        ),
    );
    let out = files.run(&["resolve", "sonarr", "example"]);
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert!(
        text.starts_with(&format!("appdata: {}\n", appdata.display())),
        "{text}"
    );
    let rows: Vec<Vec<&str>> = text
        .lines()
        .filter(|line| line.starts_with('│'))
        .map(|line| line.trim_matches('│').split('│').map(str::trim).collect())
        .collect();
    let sonarr = appdata.join("sonarr").display().to_string();
    assert_eq!(
        rows,
        [
            vec!["Role", "Instance", "Location"],
            vec!["sonarr", "sonarr", sonarr.as_str()],
            vec!["sonarr", "sonarr-4k", "/data/s4k"],
            vec![
                "example",
                "",
                "unknown: no roles directory has role example"
            ],
        ],
        "{text}"
    );
    let out = files.run(&["resolve", "sonarr", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{{\"schema\":1,\"appdata\":\"{0}\",\"roles\":[{{\"role\":\"sonarr\",\
             \"instances\":[{{\"name\":\"sonarr\",\"location\":\"{0}/sonarr\"}},\
             {{\"name\":\"sonarr-4k\",\"location\":\"/data/s4k\"}}]}}]}}\n",
            appdata.display()
        )
    );
}

/// On a terminal, the viewer: every entry that applies, each row labelled
/// with its repository, nothing called new; `q` closes it, exit 0, the
/// terminal restored.
#[test]
fn on_a_terminal_the_viewer_lists_every_entry_and_q_closes_it() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX);
    let logs = files.path("logs");
    std::fs::create_dir(&logs).expect("logs");
    let mut envs = files.pty_envs();
    envs.push(("SB_LOG_DIR", logs.display().to_string()));
    let mut pty = Pty::spawn(&["announcements"], &envs);
    assert!(pty.showing("Settings moved"), "{}", pty.contents());
    let screen = pty.contents();
    for text in [
        "2026-03-02  Saltbox  Settings moved",
        "2026-02-14  Saltbox  New defaults",
        "2026-01-10  Saltbox  Old news",
        "╭ Announcements ─",
    ] {
        assert!(screen.contains(text), "{text}: {screen}");
    }
    for text in ["Gated", " NEW ", "● "] {
        assert!(!screen.contains(text), "{text}: {screen}");
    }
    pty.send(b"q");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    pty.assert_restored();
    // The step counted what the viewer showed: the three that apply.
    assert!(
        pty.contents().contains("› 3 announcements"),
        "{}",
        pty.contents()
    );
    assert!(!files.ran(), "a playbook ran");
    let log = std::fs::read_to_string(logs.join("sb.log")).unwrap_or_default();
    assert!(log.contains("announcement viewer opened"), "{log}");
    assert!(
        !log.contains("Settings moved"),
        "no title in the log: {log}"
    );
}

/// Ctrl-C on the viewer: exit 130, quietly, the terminal restored.
#[test]
fn ctrl_c_on_the_viewer_exits_130() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX);
    let mut pty = Pty::spawn(&["announcements"], &files.pty_envs());
    assert!(pty.showing("╭ Announcements ─"), "{}", pty.contents());
    pty.send(b"\x03");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 130, "{}", pty.contents());
    pty.assert_restored();
    assert!(!pty.contents().contains("ERROR"), "{}", pty.contents());
}

/// On a terminal with nothing that applies, no viewer opens.
#[test]
fn on_a_terminal_nothing_to_show_opens_nothing() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let mut pty = Pty::spawn(&["announcements"], &files.pty_envs());
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    assert!(
        pty.contents().contains("› No announcements"),
        "{}",
        pty.contents()
    );
    assert!(
        !pty.contents().contains("╭ Announcements"),
        "{}",
        pty.contents()
    );
    pty.assert_restored();
}

/// How long a PTY test waits for the screen or for sb to exit.
const WAIT: Duration = Duration::from_secs(20);

/// sb on a PTY of 100×30 (portable-pty), its screen parsed through vt100
/// as it arrives: the log screens' harness (`logs_pty`), cut to what
/// these tests use. Why not that module itself: most of it (the
/// `systemctl` world, the open-files limit) would be dead code in this
/// test binary, which the gate's warnings refuse, as `edit.rs` found.
struct Pty {
    child: Box<dyn Child + Send + Sync>,
    _master: Box<dyn MasterPty + Send>,
    writer: Box<dyn std::io::Write + Send>,
    output: mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
}

impl Pty {
    /// sb with `args`, `common::apply_sb_env`'s environment, then
    /// `TERM=xterm-256color`, `NO_COLOR` and `envs`.
    fn spawn(args: &[&str], envs: &[(&str, String)]) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("pty");
        let mut base = common::sb();
        let mut cmd = CommandBuilder::new(base.get_program());
        for (k, v) in base.get_envs() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            }
        }
        base.args(args);
        cmd.args(base.get_args());
        // In the test's working directory, where a std `Command` starts its
        // child: portable-pty starts it in `$HOME` unless given one
        // (`CommandBuilder::cwd`, the fallback in `as_command`:
        // <https://docs.rs/crate/portable-pty/0.9.0/source/src/cmdbuilder.rs>).
        cmd.cwd(std::env::current_dir().expect("cwd"));
        cmd.env("TERM", "xterm-256color");
        cmd.env("NO_COLOR", "1");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let child = pair.slave.spawn_command(cmd).expect("spawn");
        drop(pair.slave);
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
            writer,
            output,
            parser: vt100::Parser::new(
                std::num::NonZeroU16::new(30).expect("30 rows"),
                std::num::NonZeroU16::new(100).expect("100 columns"),
                0,
            ),
        }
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
        while !self.contents().contains(text) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            match self.output.recv_timeout(left) {
                Ok(bytes) => self.parser.process(&bytes),
                Err(_) => break,
            }
        }
        self.contents().contains(text)
    }

    /// Wait for sb to exit, reading its output meanwhile.
    fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                while let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(200)) {
                    self.parser.process(&bytes);
                }
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "sb didn't exit:\n{}",
                self.contents()
            );
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(10)) {
                self.parser.process(&bytes);
            }
        }
    }

    /// The alternate screen left, mouse capture off, the cursor shown.
    fn assert_restored(&self) {
        let screen = self.parser.screen();
        assert!(!screen.alternate_screen(), "{}", screen.contents());
        assert_eq!(screen.mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        assert!(!screen.hide_cursor());
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Saltbox's and Sandbox's own files, always both (the maintainer,
/// 2026-11-17), Saltbox's first, each entry headed with its repository.
#[test]
fn both_repositories_are_always_shown() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    files.sandbox_file(SANDBOX);
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!("{SALTBOX_ONE_SHOWN}\n{SANDBOX_SHOWN}")
    );
    // Sandbox's alone: still headed with its repository.
    std::fs::remove_file(files.path("announcements.yml")).expect("saltbox file");
    let out = files.run(&[]);
    assert_eq!(stdout(&out), SANDBOX_SHOWN, "{}", both(&out));
}

/// No Sandbox checkout: Saltbox's alone, no error and no notice.
#[test]
fn a_missing_sandbox_checkout_shows_saltboxs_alone() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), SALTBOX_ONE_SHOWN);
    assert!(
        stderr(&out).contains("› 1 announcement\n"),
        "{}",
        both(&out)
    );
    assert!(
        !stderr(&out).contains("has no announcements file"),
        "{}",
        both(&out)
    );
}

/// An invalid file warns, naming it, and the other repository's
/// announcements show, exit 0 (the maintainer, 2026-11-16; ops decision
/// 31), as `sb update` and a missing checkout do.
#[test]
fn an_invalid_file_warns_and_the_other_shows() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    files.sandbox_file(INVALID);
    let sandbox = files.path("appdata/sandbox/announcements.yml");
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), SALTBOX_ONE_SHOWN);
    let warning = format!(
        "Sandbox announcements skipped: error loading announcement file '{}': \
         error parsing announcement YAML:",
        sandbox.display()
    );
    assert!(stderr(&out).contains(&warning), "{}", both(&out));
    assert!(
        stderr(&out).contains("› 1 announcement\n"),
        "{}",
        both(&out)
    );
    // Both invalid: two warnings, nothing to show, exit 0.
    files.saltbox_file(INVALID);
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), "");
    for repo in ["Saltbox", "Sandbox"] {
        assert!(
            stderr(&out).contains(&format!("{repo} announcements skipped:")),
            "{repo}: {}",
            both(&out)
        );
    }
    assert!(
        stderr(&out).contains("› No announcements"),
        "{}",
        both(&out)
    );
    // Saltbox's invalid, Sandbox's fine: the same rule.
    files.sandbox_file(SANDBOX);
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), SANDBOX_SHOWN);
    assert!(
        stderr(&out).contains("Saltbox announcements skipped: error loading announcement file"),
        "{}",
        both(&out)
    );
}

/// On a terminal, one list for both repositories, each row labelled with
/// its own; the pane names the selected entry's.
#[test]
fn on_a_terminal_both_repositories_share_the_list() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    files.sandbox_file(SANDBOX);
    let mut pty = Pty::spawn(&["announcements"], &files.pty_envs());
    assert!(pty.showing("Sandbox news"), "{}", pty.contents());
    let screen = pty.contents();
    assert!(screen.contains("╭ Announcements ─"), "no count: {screen}");
    assert!(
        !screen.contains("● ") && !screen.contains(" NEW "),
        "{screen}"
    );
    assert!(
        screen.contains("2026-04-01  Sandbox  Sandbox news")
            && screen.contains("2026-01-10  Saltbox  Old news"),
        "{screen}"
    );
    // Newest first: Sandbox's, in its pane.
    assert!(screen.contains("╭ Sandbox "), "{screen}");
    pty.send(b"j");
    assert!(pty.showing("╭ Saltbox "), "{}", pty.contents());
    pty.send(b"q");
    assert!(pty.exit().success(), "{}", pty.contents());
    pty.assert_restored();
}

/// A checkout that is there without its announcements file (one older
/// than the file, the maintainer's Sandbox on 2026-11-17) is named in a
/// notice, and the run log records the path read and that the file is
/// missing; a checkout that isn't there says nothing (a server without
/// Sandbox).
#[test]
fn a_checkout_without_its_file_says_so() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    let out = files.run(&[]);
    assert!(out.status.success(), "{}", both(&out));
    assert!(
        !stderr(&out).contains("has no announcements file"),
        "{}",
        both(&out)
    );
    std::fs::create_dir_all(files.path("appdata/sandbox")).expect("checkout");
    let logs = files.path("logs");
    std::fs::create_dir(&logs).expect("logs");
    let out = files.run_logged(&[], Some(&logs));
    assert!(out.status.success(), "{}", both(&out));
    let sandbox = files.path("appdata/sandbox/announcements.yml");
    let wanted = format!("› Sandbox has no announcements file: {}", sandbox.display());
    assert!(stderr(&out).contains(&wanted), "{wanted}:\n{}", both(&out));
    let log = std::fs::read_to_string(logs.join("sb.log")).unwrap_or_default();
    let read = log
        .lines()
        .find(|line| line.contains("announcements read") && line.contains("repo=\"Sandbox\""))
        .unwrap_or_else(|| panic!("no Sandbox record: {log}"));
    assert!(
        read.contains(&sandbox.display().to_string()) && read.contains("file=\"missing\""),
        "{read}"
    );
}

// `sb announcements preview` and `check` (ops spec, "`sb announcements
// preview`" and "`sb announcements check`"; decisions 34 and 35): the
// checkouts made git repositories with the host's git, the file at a ref
// against the working tree.

/// `git <args>` in `dir`, which must succeed, with none of the host's git
/// settings (sb-repo's tests' helper); its stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.excludesFile=/dev/null"])
        .args(["-c", "core.attributesFile=/dev/null"])
        .args(["-c", "user.name=sb", "-c", "user.email=sb"])
        .args(["-c", "init.defaultBranch=master"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The checkout at `dir` (Saltbox's root, or Sandbox's) a git repository
/// whose one commit holds `committed` as its announcements.yml (a README
/// alone when `None`), then `tree` written over it.
fn repository(dir: &Path, committed: Option<&str>, tree: &str) {
    std::fs::create_dir_all(dir).expect("checkout");
    let committed = committed.map(|text| with_missing(dir, text));
    let tree = with_missing(dir, tree);
    git(dir, &["init", "--quiet"]);
    let file = dir.join("announcements.yml");
    if let Some(text) = committed {
        std::fs::write(&file, &text).expect("committed");
        git(dir, &["add", "announcements.yml"]);
    } else {
        std::fs::write(dir.join("README"), "x\n").expect("readme");
        git(dir, &["add", "README"]);
    }
    git(dir, &["commit", "--quiet", "-m", "before"]);
    std::fs::write(&file, tree).expect("tree");
}

/// `text` with `MISSING` made a path under `dir` that can't exist, so no
/// file on the host decides the gated entry.
fn with_missing(dir: &Path, text: &str) -> String {
    text.replace("MISSING", &dir.join("missing/file").display().to_string())
}

impl Files {
    fn saltbox_repository(&self, committed: Option<&str>, tree: &str) {
        repository(self.dir.path(), committed, tree);
    }

    fn sandbox_repository(&self, committed: Option<&str>, tree: &str) {
        repository(&self.path("appdata/sandbox"), committed, tree);
    }

    /// The playbook stand-in that records `$PWD $@` in `record`, and
    /// exits `code`.
    fn recording_playbook(&self, code: i32) {
        let playbook = self.path("ansible-playbook");
        sb_cli_core::testing::write_program(
            &playbook,
            format!(
                "#!/bin/sh\necho \"$PWD $*\" >> '{}'\nexit {code}\n",
                self.path("record").display()
            ),
        );
    }

    fn recorded(&self) -> String {
        std::fs::read_to_string(self.path("record")).unwrap_or_default()
    }
}

/// Piped: the entries new since `HEAD` (the working tree's edit) inline,
/// the old one not; the step's count; the migration table, the would-run
/// line and the dry-run line, nothing run, exit 0; no Sandbox checkout,
/// none of its lines.
#[test]
fn preview_shows_what_update_would_and_dry_runs_the_migrations() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    let shown = stdout(&out);
    assert!(
        shown.starts_with(
            "# Saltbox Announcement - February 14, 2026\n\n### What changed\n\n```yaml\nnetwork: saltbox\n```\n\n\
             # Saltbox Announcement - March 2, 2026\n"
        ),
        "{}",
        both(&out)
    );
    assert!(!shown.contains("January 10"), "{}", both(&out));
    assert!(shown.contains(TABLE_LINE), "{}", both(&out));
    assert!(shown.contains("settings_move"), "{}", both(&out));
    let err = stderr(&out);
    for line in [
        "Saltbox: 2 new since HEAD",
        "Displaying new announcements",
        "Would run: sb install settings_move\n",
        "Dry run: nothing was run; --run-migrations runs them.\n",
    ] {
        assert!(err.contains(line), "{line}:\n{}", both(&out));
    }
    assert!(!err.contains("Sandbox"), "{}", both(&out));
    assert!(!files.ran(), "a playbook ran");
}

/// `--since`: a ref without the file makes every entry new; one git
/// doesn't know is named, exit 1; nothing new shows nothing.
#[test]
fn preview_since_a_ref() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(None, SALTBOX_ONE);
    let dir = files.dir.path();
    git(dir, &["tag", "empty"]);
    git(dir, &["add", "announcements.yml"]);
    git(dir, &["commit", "--quiet", "-m", "one"]);
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(stdout(&out), "", "{}", both(&out));
    assert!(
        stderr(&out).contains("Saltbox: 0 new since HEAD"),
        "{}",
        both(&out)
    );
    let out = files.run(&["preview", "--since", "empty"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(stdout(&out), SALTBOX_ONE_SHOWN, "{}", both(&out));
    let err = stderr(&out);
    assert!(
        err.contains("Saltbox has no announcements.yml at empty: every entry is new"),
        "{}",
        both(&out)
    );
    assert!(err.contains("Saltbox: 1 new since empty"), "{}", both(&out));
    let out = files.run(&["preview", "--since", "nope"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let wanted = format!(
        "  error reading Saltbox announcements at 'nope'\n  'nope' isn't a commit in {}\n",
        dir.display()
    );
    assert!(stderr(&out).contains(&wanted), "{wanted}\n{}", both(&out));
}

/// Both checkouts without `--repo`, Saltbox's first; `--repo` one alone;
/// `--repo sandbox` without its checkout: the error, exit 1.
#[test]
fn preview_one_repository_or_both() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(None, SALTBOX_ONE);
    files.sandbox_repository(None, SANDBOX);
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!("{SALTBOX_ONE_SHOWN}\n{SANDBOX_SHOWN}"),
        "{}",
        both(&out)
    );
    let out = files.run(&["preview", "--repo", "sandbox"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(stdout(&out), SANDBOX_SHOWN, "{}", both(&out));
    assert!(!stderr(&out).contains("Saltbox"), "{}", both(&out));
    std::fs::remove_dir_all(files.path("appdata/sandbox")).expect("remove");
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(stdout(&out), SALTBOX_ONE_SHOWN, "{}", both(&out));
    let out = files.run(&["preview", "--repo", "sandbox"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stderr(&out).contains("error reading Sandbox announcements at 'HEAD'"),
        "{}",
        both(&out)
    );
}

/// An invalid file at the ref is `update`'s warning, that checkout
/// skipped, exit 0.
#[test]
fn preview_warns_about_an_invalid_file_at_the_ref() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(INVALID), SALTBOX_ONE);
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(stdout(&out), "", "{}", both(&out));
    assert!(
        stderr(&out)
            .contains("Saltbox announcements skipped: error loading before announcement file"),
        "{}",
        both(&out)
    );
}

/// `--run-migrations` piped: no question; `update`'s runner runs the tag
/// in its checkout; a failing playbook is `update`'s error with its
/// `sb install` line, exit 1.
#[test]
fn preview_runs_the_migrations_with_the_flag() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    files.recording_playbook(0);
    let out = files.run(&["preview", "--run-migrations"]);
    assert!(out.status.success(), "{}", both(&out));
    let err = stderr(&out);
    for line in [
        "Starting migration execution",
        "Running migration 'settings_move' for Saltbox repository",
        "All migrations completed successfully",
    ] {
        assert!(err.contains(line), "{line}:\n{}", both(&out));
    }
    assert!(!err.contains("Would run"), "{}", both(&out));
    let recorded = files.recorded();
    assert!(recorded.contains("--tags=settings_move"), "{recorded}");
    files.recording_playbook(2);
    let out = files.run(&["preview", "--run-migrations"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stderr(&out).contains(
            "failed to execute migration 'settings_move' for Saltbox repository \
             (to run by hand: sb install settings_move)"
        ),
        "{}",
        both(&out)
    );
}

/// `update`'s comparison record for Saltbox (ops decision 54), in the
/// test's state directory.
fn record(files: &Files) -> PathBuf {
    files.path("var/lib/sb/announcements-since-saltbox")
}

/// `--run-migrations --since <commit>` that ran every migration removes
/// Saltbox's comparison record when it holds that commit, so the next
/// update doesn't offer them again; a record of another commit, or a run
/// whose migration failed, leaves it.
#[test]
fn preview_run_migrations_clears_the_matching_record() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    let head = git(files.dir.path(), &["rev-parse", "HEAD"])
        .trim()
        .to_owned();
    std::fs::create_dir_all(files.path("var/lib/sb")).expect("state");
    let since = &head[..7];
    // An invented commit id: another record's.
    let other = "1".repeat(40);
    for (recorded, code, kept) in [(&other, 0, true), (&head, 2, true), (&head, 0, false)] {
        std::fs::write(record(&files), format!("{recorded}\n")).expect("record");
        files.recording_playbook(code);
        let out = files.run(&["preview", "--since", since, "--run-migrations"]);
        assert_eq!(out.status.success(), code == 0, "{}", both(&out));
        assert_eq!(
            record(&files).exists(),
            kept,
            "{recorded} {code}: {}",
            both(&out)
        );
    }
}

/// On a terminal: the viewer with the new entries marked, `q`, the table
/// and `update`'s question; `y` gives the would-run lines, nothing run.
#[test]
fn preview_on_a_terminal_asks_and_dry_runs() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    let mut pty = Pty::spawn(&["announcements", "preview"], &files.pty_envs());
    assert!(pty.showing("╭ Announcements · "), "{}", pty.contents());
    let screen = pty.contents();
    assert!(screen.contains("● "), "no new mark: {screen}");
    assert!(screen.contains("Old news"), "{screen}");
    pty.send(b"q");
    assert!(pty.showing("Run all migration tags?"), "{}", pty.contents());
    assert!(
        pty.contents().contains("settings_move"),
        "{}",
        pty.contents()
    );
    pty.send(b"y\r");
    assert!(
        pty.showing("Would run: sb install settings_move"),
        "{}",
        pty.contents()
    );
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    assert!(
        pty.contents().contains("Dry run: nothing was run"),
        "{}",
        pty.contents()
    );
    pty.assert_restored();
    assert!(!files.ran(), "a playbook ran");
}

/// On a terminal with `--run-migrations`: `y` runs them; Ctrl-C on the
/// viewer ends with 130.
#[test]
fn preview_on_a_terminal_runs_when_asked_and_ctrl_c_ends_it() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    files.recording_playbook(0);
    let mut pty = Pty::spawn(
        &["announcements", "preview", "--run-migrations"],
        &files.pty_envs(),
    );
    assert!(pty.showing("╭ Announcements · "), "{}", pty.contents());
    pty.send(b"q");
    assert!(pty.showing("Run all migration tags?"), "{}", pty.contents());
    pty.send(b"y\r");
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    assert!(
        files.recorded().contains("--tags=settings_move"),
        "{}",
        pty.contents()
    );
    let mut pty = Pty::spawn(&["announcements", "preview"], &files.pty_envs());
    assert!(pty.showing("╭ Announcements · "), "{}", pty.contents());
    pty.send(b"\x03");
    let status = pty.exit();
    assert_eq!(status.exit_code(), 130, "{}", pty.contents());
    pty.assert_restored();
    // Nothing was going to run: no migration is named.
    assert!(
        !pty.contents().contains("Migrations interrupted"),
        "{}",
        pty.contents()
    );
}

/// On a terminal, `n` to the question: `update`'s skipped warning,
/// nothing run, exit 0.
#[test]
fn preview_on_a_terminal_declined() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(Some(SALTBOX_ONE), SALTBOX);
    let mut pty = Pty::spawn(&["announcements", "preview"], &files.pty_envs());
    assert!(pty.showing("╭ Announcements · "), "{}", pty.contents());
    pty.send(b"q");
    assert!(pty.showing("Run all migration tags?"), "{}", pty.contents());
    pty.send(b"n\r");
    assert!(
        pty.showing("Skipped migrations: Saltbox settings_move"),
        "{}",
        pty.contents()
    );
    let status = pty.exit();
    assert!(status.success(), "{status:?}\n{}", pty.contents());
    assert!(!pty.contents().contains("Would run"), "{}", pty.contents());
    assert!(!files.ran(), "a playbook ran");
}

/// A file at the ref that isn't text sb reads (over 1 MiB) is `update`'s
/// warning for it, that checkout skipped; `--since` a branch.
#[test]
fn preview_a_big_file_at_the_ref_and_a_branch() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let big = format!("announcements: []\n#{}\n", "x".repeat(1 << 20));
    files.saltbox_repository(Some(&big), SALTBOX_ONE);
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    assert!(
        stderr(&out)
            .contains("Saltbox announcements skipped: error loading before announcement file")
            && stderr(&out).contains("HEAD:announcements.yml is bigger than 1048576 bytes"),
        "{}",
        both(&out)
    );
    let dir = files.dir.path();
    git(dir, &["checkout", "--quiet", "-b", "develop"]);
    git(dir, &["add", "announcements.yml"]);
    git(dir, &["commit", "--quiet", "-m", "one"]);
    std::fs::write(dir.join("announcements.yml"), with_missing(dir, SALTBOX)).expect("tree");
    let out = files.run(&["preview", "--since", "develop"]);
    assert!(out.status.success(), "{}", both(&out));
    assert!(
        stderr(&out).contains("Saltbox: 2 new since develop"),
        "{}",
        both(&out)
    );
}

/// A good file: `no problems`, exit 0. Without a file, both checkouts'
/// own files; one without its file is named.
#[test]
fn check_a_good_file_and_both_checkouts() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    std::fs::create_dir_all(files.path("appdata/sandbox")).expect("checkout");
    let out = files.run(&["check"]);
    assert!(out.status.success(), "{}", both(&out));
    let saltbox = files.path("announcements.yml");
    let sandbox = files.path("appdata/sandbox/announcements.yml");
    assert_eq!(
        stdout(&out),
        format!(
            "note: Sandbox has no announcements file: {}\n{}:\n  no problems\n",
            sandbox.display(),
            saltbox.display()
        ),
        "{}",
        both(&out)
    );
    files.sandbox_file(SANDBOX);
    let out = files.run(&["check"]);
    assert!(out.status.success(), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{}:\n  no problems\n{}:\n  no problems\n",
            saltbox.display(),
            sandbox.display()
        ),
        "{}",
        both(&out)
    );
    std::fs::remove_file(&saltbox).expect("remove");
    std::fs::remove_dir_all(files.path("appdata")).expect("remove");
    let out = files.run(&["check"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stderr(&out).contains("no announcements file to check"),
        "{}",
        both(&out)
    );
}

/// The spec's binhex example, as written (the announcement-conditions
/// spec, Examples; success criterion 4): shown on a server running
/// qbittorrentvpn as an instance named `qbit-private`, whatever the role's
/// default name, and hidden while no instance's folder is there. Both
/// roles are retired; `{appdata}` is the test's own directory, the
/// harness's stand-in for an invented `/srv/appdata`.
#[test]
fn the_binhex_example_follows_an_instance_of_any_name() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    for (role, kind) in [
        ("delugevpn", "single: \"delugevpn\""),
        ("qbittorrentvpn", "multi: [\"qbittorrentvpn\"]"),
    ] {
        let path = files.path(&format!("roles_retired/{role}.yml"));
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(
            path,
            format!(
                "schema: 1\ninstances:\n  {kind}\npaths:\n  folder: \"{{name}}\"\n  \
                 location: \"{{appdata}}/{{folder}}\"\nretired: \"2027-01-10\"\n"
            ),
        )
        .expect("metadata");
    }
    files.saltbox_file(
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"Removed roles: binhex torrent clients\"\n    \
         conditions:\n      - any:\n          - role: delugevpn\n          - role: qbittorrentvpn\n    \
         message: binhex-removed\n",
    );
    let shown = || {
        let out = files.run(&[]);
        assert_eq!(out.status.code(), Some(0), "{}", both(&out));
        stdout(&out).contains("binhex-removed")
    };
    assert!(!shown(), "neither role runs");
    let inventory = files.path("inventories/host_vars/localhost.yml");
    let text = std::fs::read_to_string(&inventory).expect("inventory");
    std::fs::write(
        &inventory,
        text + "qbittorrentvpn_instances:\n  - qbit-private\n",
    )
    .expect("inventory");
    std::fs::create_dir_all(files.path("appdata/qbittorrentvpn")).expect("default folder");
    assert!(
        !shown(),
        "the configured instances replace the default name; qbit-private's folder isn't there"
    );
    std::fs::create_dir_all(files.path("appdata/qbit-private")).expect("instance folder");
    assert!(shown(), "the instance qbit-private runs");
    // Shown because the condition holds, not because it's unknown: both
    // roles' answers are known.
    let out = files.run(&["resolve", "qbittorrentvpn", "delugevpn", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{{\"schema\":1,\"appdata\":\"{0}\",\"roles\":[{{\"role\":\"qbittorrentvpn\",\
             \"instances\":[{{\"name\":\"qbit-private\",\"location\":\"{0}/qbit-private\"}}]}},\
             {{\"role\":\"delugevpn\",\"instances\":[{{\"name\":\"delugevpn\",\
             \"location\":\"{0}/delugevpn\"}}]}}]}}\n",
            files.path("appdata").display()
        )
    );
}

/// `SB_SANDBOX_DIR` moves the Sandbox checkout from
/// `<server_appdata_path>/sandbox`: its announcements and its roles are
/// read there, and not at the default place.
#[test]
fn sb_sandbox_dir_moves_the_sandbox_checkout() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_file(SALTBOX_ONE);
    // A Sandbox checkout with its role and file, and a decoy at the
    // default place with others, read only while the variable is unset.
    let sandbox = |dir: &Path, role: &str, announcements: &str| {
        let meta = dir.join("roles").join(role).join("meta");
        std::fs::create_dir_all(&meta).expect("role");
        std::fs::write(
            meta.join("saltbox_role.yml"),
            format!(
                "schema: 1\ninstances:\n  single: \"{role}\"\npaths:\n  folder: \"{{name}}\"\n  \
                 location: \"{{appdata}}/{{folder}}\"\n"
            ),
        )
        .expect("metadata");
        std::fs::write(dir.join("announcements.yml"), announcements).expect("sandbox file");
    };
    let elsewhere = files.path("checkouts/sandbox");
    sandbox(&elsewhere, "lumen", SANDBOX);
    let decoy = "announcements:\n  - date: \"2026-05-02\"\n    title: \"Decoy news\"\n    \
                 message: From the default place.\n";
    let decoy_shown = "# Sandbox Announcement - May 2, 2026\n\nFrom the default place.\n";
    sandbox(&files.path("appdata/sandbox"), "glimmer", decoy);
    let moved = [("SB_SANDBOX_DIR", elsewhere.as_path())];
    let resolve = ["resolve", "--repo", "sandbox", "lumen", "glimmer", "--json"];
    let appdata = files.path("appdata").display().to_string();
    let found = |role: &str| {
        format!(
            "{{\"role\":\"{role}\",\"instances\":[{{\"name\":\"{role}\",\
             \"location\":\"{appdata}/{role}\"}}]}}"
        )
    };
    let unknown = |role: &str| {
        format!("{{\"role\":\"{role}\",\"unknown\":\"no roles directory has role {role}\"}}")
    };
    let answers = |lumen: String, glimmer: String| {
        format!("{{\"schema\":1,\"appdata\":\"{appdata}\",\"roles\":[{lumen},{glimmer}]}}\n")
    };

    let out = files.run_with(&[], &moved);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!("{SALTBOX_ONE_SHOWN}\n{SANDBOX_SHOWN}")
    );
    let out = files.run_with(&resolve, &moved);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), answers(found("lumen"), unknown("glimmer")));

    // Unset, Sandbox is `<appdata>/sandbox`: the decoy's file and role.
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), format!("{SALTBOX_ONE_SHOWN}\n{decoy_shown}"));
    let out = files.run(&resolve);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(stdout(&out), answers(unknown("lumen"), found("glimmer")));
}

/// `sb announcements` and `preview` show and hide the same entries by
/// their conditions (the announcement-conditions spec, "Deciding an
/// entry" and "Where it applies").
#[test]
fn announcements_and_preview_decide_alike() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    conditions::write_tree(&files.path("appdata"));
    conditions::add_inventory(files.dir.path());
    for (path, text) in conditions::METADATA {
        let path = files.path(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("metadata");
    }
    files.saltbox_repository(Some(SALTBOX_ONE), &conditions::entries());
    let out = files.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    conditions::assert_decided(&stdout(&out));
    let out = files.run(&["preview"]);
    assert!(out.status.success(), "{}", both(&out));
    let shown = stdout(&out);
    conditions::assert_decided(&shown);
    assert!(
        stderr(&out).contains("Saltbox: 8 new since HEAD"),
        "{}",
        both(&out)
    );
    // Each entry's condition line, under its heading.
    let uhd = files.path("appdata/sonarr-uhd");
    for line in [
        format!(
            "Conditions: holds; role sonarr holds at {}\n\nshown-sonarr",
            uhd.display()
        ),
        "Conditions: unknown; role example unknown\n\nshown-role-unknown".to_string(),
        format!(
            "Conditions: holds; file {{role:sonarr}}/config.xml holds at {}/config.xml",
            uhd.display()
        ),
    ] {
        assert!(shown.contains(&line), "{line}:\n{shown}");
    }
    // The shown entry's migration once; the hidden one's never.
    assert!(
        shown.contains("folder_match {appdata}/present/app-\\d holds"),
        "a pattern as written:\n{shown}"
    );
    let err = stderr(&out);
    let would = |tag: &str| err.matches(&format!("Would run: sb install {tag}")).count();
    assert_eq!(would(conditions::SHOWN_TAG), 1, "{err}");
    assert_eq!(would(conditions::HIDDEN_TAG), 0, "{err}");
}

/// `check` says a file's unsupported version once, for the file, and
/// counts it.
#[test]
fn check_names_an_unsupported_version_once() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(None, SALTBOX_ONE);
    let file = files.path("versioned.yml");
    std::fs::write(
        &file,
        "schema: 2\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"A\"\n    \
         message: \"M\"\n  - date: \"2027-01-11\"\n    title: \"B\"\n    message: \"M\"\n",
    )
    .expect("file");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{}:\n  the file's `schema: 2` isn't a version sb supports [ANN-F010]\n  1 problem\n",
            file.display()
        ),
        "{}",
        both(&out)
    );
    assert!(
        stderr(&out).contains("announcements check found 1 problem\n"),
        "{}",
        both(&out)
    );
}

/// `check` ends each problem line with its code, and not a note or the
/// count; names each entry key it doesn't know; types a condition's
/// plain value as YAML 1.1 does; and reports an unsupported version in a
/// file with no entries (the maintainer, 2026-12-10).
#[test]
fn check_prints_codes_unknown_keys_and_an_empty_files_version() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(None, SALTBOX_ONE);
    let file = files.path("coded.yml");
    std::fs::write(
        &file,
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"Typo\"\n    message: \"M\"\n    \
         condition:\n      - folder: \"/srv/x\"\n  - date: \"2027-01-11\"\n    title: \"Words\"\n    \
         message: \"M\"\n    conditions:\n      - role: yes\n  - date: \"2027-01-12\"\n    \
         title: \"Literal\"\n    message: \"M\"\n    conditions:\n      \
         - folder_match: \"/srv/x\"\n    migration:\n      tag: x\n",
    )
    .expect("file");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{}:\n  entry 1 (2027-01-10, \"Typo\"): `condition` isn't an entry key; the keys are \
             date, title, message, migration and conditions [ANN-E004]\n  \
             entry 2 (2027-01-11, \"Words\"): conditions[0].role: `yes` must be a string \
             [ANN-C010]\n  \
             entry 3 (2027-01-12, \"Literal\"): conditions[0].folder_match: `/srv/x` has no \
             metacharacters; use `folder` [ANN-C040]\n  \
             note: migration tags not checked: no cached tags for Saltbox at its checkout's \
             commit (sb list caches them)\n  3 problems\n",
            file.display()
        ),
        "{}",
        both(&out)
    );
    assert!(
        stderr(&out).contains("announcements check found 3 problems\n"),
        "{}",
        both(&out)
    );
    std::fs::write(&file, "schema: 2\nannouncements: []\n").expect("file");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{}:\n  the file's `schema: 2` isn't a version sb supports [ANN-F010]\n  1 problem\n",
            file.display()
        ),
        "{}",
        both(&out)
    );
}

/// A bad file: every problem with its entry, exit 1 and the count; the
/// migration tag checked against a tags cache fresh for the checkout's
/// commit, skipped with a note when it isn't; a file that doesn't parse
/// is the loader's issues.
#[test]
fn check_a_bad_file() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let bad = "announcements:\n  - date: \"2026-02-30\"\n    title: \"Bad\"\n    \
               message: \"<b>x</b>\"\n    required_folder: relative\n    \
               migration:\n      required: true\n      tag: plx\n  - title: \"Bad\"\n";
    files.saltbox_repository(None, SALTBOX_ONE);
    let file = files.path("bad.yml");
    std::fs::write(&file, bad).expect("bad");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let note = "  note: migration tags not checked: no cached tags for Saltbox at its \
                checkout's commit (sb list caches them)\n";
    let expected = |tag_line: &str, note: &str, count: usize| {
        format!(
            "{}:\n  entry 1 (2026-02-30, \"Bad\"): `date` '2026-02-30' isn't a date as YYYY-MM-DD [ANN-E002]\n  \
             entry 1 (2026-02-30, \"Bad\"): `required_folder` is read only by sb-go; use `conditions` [ANN-E010]\n  \
             entry 1 (2026-02-30, \"Bad\"): `message` has HTML, which sb shows as text: '<b>' [ANN-E020]\n  \
             entry 1 (2026-02-30, \"Bad\"): `message` has HTML, which sb shows as text: '</b>' [ANN-E020]\n\
             {tag_line}  entry 2 (no date, \"Bad\"): `date` is missing [ANN-E001]\n  \
             entry 2 (no date, \"Bad\"): `message` is missing [ANN-E001]\n{note}  {count} problems\n",
            file.display()
        )
    };
    assert_eq!(stdout(&out), expected("", note, 6), "{}", both(&out));
    assert!(
        stderr(&out).contains("announcements check found 6 problems"),
        "{}",
        both(&out)
    );
    // A cache at another commit is stale: still skipped.
    let cache = files.path("cache.json");
    let write_cache = |commit: &str| {
        std::fs::write(
            &cache,
            format!(
                "{{\"{}\": {{\"commit\": \"{commit}\", \"tags\": [\"plex\", \"sonarr\"]}}}}",
                files.dir.path().display()
            ),
        )
        .expect("cache");
    };
    write_cache("0000000000000000000000000000000000000000");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(stdout(&out), expected("", note, 6), "{}", both(&out));
    let head = git(files.dir.path(), &["rev-parse", "HEAD"]);
    write_cache(head.trim());
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let tag_line = "  entry 1 (2026-02-30, \"Bad\"): `migration.tag` 'plx' isn't one of \
                    Saltbox's tags; did you mean 'plex'? [ANN-E031]\n";
    assert_eq!(stdout(&out), expected(tag_line, "", 7), "{}", both(&out));
    std::fs::write(&file, INVALID).expect("invalid");
    let out = files.run(&["check", file.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stdout(&out).contains("  error parsing announcement YAML: bad.yml:2:"),
        "{}",
        both(&out)
    );
    assert!(
        stdout(&out).contains(" [ANN-F004]\n  1 problem\n"),
        "{}",
        both(&out)
    );
    assert!(
        stderr(&out).contains("announcements check found 1 problem\n"),
        "{}",
        both(&out)
    );
}

/// `check` with `--repo`, and a given file that is Sandbox's own: the
/// tags it is checked against are Sandbox's, the other's named; a given
/// file that isn't there, a directory, and text from the file escaped.
#[test]
fn check_a_given_files_repository_and_reading() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    files.saltbox_repository(None, SALTBOX_ONE);
    files.sandbox_repository(None, SANDBOX);
    let head = |dir: &Path| git(dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let sandbox = files.path("appdata/sandbox");
    std::fs::write(
        files.path("cache.json"),
        format!(
            "{{\"{}\": {{\"commit\": \"{}\", \"tags\": [\"plex\"]}}, \
             \"{}\": {{\"commit\": \"{}\", \"tags\": [\"autobrr\"]}}}}",
            files.dir.path().display(),
            head(files.dir.path()),
            sandbox.display(),
            head(&sandbox)
        ),
    )
    .expect("cache");
    let migrating = "announcements:\n  - date: \"2026-01-02\"\n    title: \"Don't miss \\\"this\\\"\"\n    \
                     message: Text.\n    migration:\n      required: true\n      tag: plex\n";
    let own = sandbox.join("announcements.yml");
    std::fs::write(&own, migrating).expect("own");
    let out = files.run(&["check", own.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let line = "  entry 1 (2026-01-02, \"Don't miss \"this\"\"): `migration.tag` 'plex' isn't \
                one of Sandbox's tags; it is Saltbox's tag [ANN-E031]\n";
    assert!(stdout(&out).contains(line), "{line}\n{}", both(&out));
    let elsewhere = files.path("elsewhere.yml");
    std::fs::write(&elsewhere, migrating).expect("elsewhere");
    let out = files.run(&["check", elsewhere.to_str().expect("utf-8")]);
    assert!(out.status.success(), "{}", both(&out));
    let out = files.run(&[
        "check",
        elsewhere.to_str().expect("utf-8"),
        "--repo",
        "sandbox",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(stdout(&out).contains(line), "{}", both(&out));
    let out = files.run(&["check", "--repo", "sandbox"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        !stdout(&out).contains(&files.path("announcements.yml").display().to_string()),
        "{}",
        both(&out)
    );
    let missing = files.path("missing.yml");
    let out = files.run(&["check", missing.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stdout(&out).contains(&format!(
            "  error reading announcement file: {} doesn't exist [ANN-F005]\n",
            missing.display()
        )),
        "{}",
        both(&out)
    );
    let out = files.run(&["check", files.path("appdata").to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    assert!(
        stdout(&out)
            .contains("  error reading announcement file: isn't a regular file [ANN-F005]\n"),
        "{}",
        both(&out)
    );
}

/// Entries with `conditions` (the announcement-conditions spec, "Deciding
/// an entry"): one whose folder is there is shown, one whose folder is
/// missing is hidden, one that is invalid is hidden with a warning, and
/// each decided one leaves an `announcement conditions` record. One
/// gated only by the legacy `required_folder` is shown, though its folder
/// is missing (ADR-037).
#[test]
fn conditions_decide_which_entries_show() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let present = files.path("present");
    std::fs::create_dir(&present).expect("present");
    files.saltbox_file(&format!(
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"Shown\"\n    message: Here.\n    \
         conditions:\n      - folder: \"{present}\"\n  - date: \"2027-01-11\"\n    \
         title: \"Hidden\"\n    message: Not here.\n    conditions:\n      \
         - not:\n          folder: \"{present}\"\n  - date: \"2027-01-12\"\n    \
         title: \"Invalid\"\n    message: Broken.\n    conditions:\n      - nope: x\n  \
         - date: \"2027-01-09\"\n    title: \"Legacy\"\n    message: Everyone.\n    \
         required_folder: \"{present}/missing\"\n",
        present = present.display()
    ));
    let logs = files.path("logs");
    let out = files.run_logged(&[], Some(&logs));
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        stdout(&out),
        "# Saltbox Announcement - January 9, 2027\n\nEveryone.\n\n\
         # Saltbox Announcement - January 10, 2027\n\nHere.\n",
        "{}",
        both(&out)
    );
    let log = std::fs::read_to_string(logs.join("sb.log")).unwrap_or_default();
    let record = |title: &str| {
        log.lines()
            .find(|line| line.contains("announcement conditions") && line.contains(title))
            .unwrap_or_else(|| panic!("no record for {title}: {log}"))
            .to_owned()
    };
    assert!(record("title=Shown").contains("result=holds"), "{log}");
    assert!(record("title=Hidden").contains("result=fails"), "{log}");
    assert!(
        log.lines().any(
            |line| line.contains("announcement hidden: invalid condition")
                && line.contains("title=Invalid")
                && line.contains("unknown kind `nope`")
        ),
        "{log}"
    );
}

/// `check`'s role rule (the announcement-conditions spec, "`sb
/// announcements check`, added rules"): on each checkout's own file, each
/// role without metadata its entries can see is named; Sandbox's entries
/// see Sandbox's roles, then Saltbox's; a file that isn't a checkout's
/// own isn't checked for roles.
#[test]
fn check_names_roles_without_metadata() {
    if !root_gate::requested() {
        return;
    }
    let files = Files::new();
    let text = "announcements:\n  - date: \"2027-04-01\"\n    title: \"Roles\"\n    \
                message: Text.\n    conditions:\n      - any:\n          - role: sonarr\n          \
                - role: example\n          - role: extra\n";
    files.saltbox_repository(None, text);
    files.sandbox_repository(None, text);
    let put = |path: PathBuf| {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, "schema: 1\ninstances:\n  single: \"xx\"\n").expect("metadata");
    };
    put(files.path("roles/sonarr/meta/saltbox_role.yml"));
    put(files.path("appdata/sandbox/roles/extra/meta/saltbox_role.yml"));
    let missing = |role: &str, index: usize| {
        format!(
            "  entry 1 (2027-04-01, \"Roles\"): conditions[0].any[{index}].role: `role` '{role}' \
             has no metadata sb can read; the entry is shown to everyone running sb [ANN-C050]\n"
        )
    };
    let out = files.run(&["check"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let shown = stdout(&out);
    let (saltbox, sandbox) = shown
        .split_once("sandbox/announcements.yml:")
        .expect("both files");
    assert!(saltbox.contains(&missing("example", 1)), "{shown}");
    assert!(saltbox.contains(&missing("extra", 2)), "{shown}");
    assert!(sandbox.contains(&missing("example", 1)), "{shown}");
    assert!(!sandbox.contains("'extra'"), "{shown}");
    assert!(!shown.contains("'sonarr'"), "{shown}");
    let elsewhere = files.path("elsewhere.yml");
    std::fs::write(&elsewhere, text).expect("elsewhere");
    let out = files.run(&["check", elsewhere.to_str().expect("utf-8")]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert!(!stdout(&out).contains("has no metadata"), "{}", both(&out));
}
