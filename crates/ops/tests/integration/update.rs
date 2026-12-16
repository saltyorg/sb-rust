//! `sb update` in process (ops spec, "`sb update`"; module build M84 and
//! M85): sb-ops' `update::run` on the harness's Saltbox host (stand-in
//! apt, which update never runs, and `ansible-playbook`, python-env's
//! stand-in tree, Saltbox and Sandbox checkouts of stand-in remotes with real git, `file://` only,
//! sb-config's fixtures and its fake for the credential checks), release's
//! fake GitHub for self-update, and runners drawing to memory, as any user
//! (the fixtures' Saltbox user is one no host has, so ownership is
//! skipped). The binary's run as root is crates/sb/tests/update.rs.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sb_ansible::Ansible;
use sb_ansible::TagCache;
use sb_cli_core::build_info::{BuildInfo, Channel};
use sb_cli_core::cancel::Shutdown;
use sb_completion::install::Paths;
use sb_config::http;
use sb_config::run::Settings;
use sb_host::disk::{Disk, Stats};
use sb_ops::completions::Refresh;
use sb_ops::testing::{Host, Saltbox};
use sb_ops::update::{self, Migrations, Update, UpdateArgs};
use sb_ops::{Checkout, Checkouts};
use sb_release::testing::{Answer, Fake, stand_in};
use sb_release::{GithubRepo, Releases, SelfUpdate};
use sb_repo::Answer as BranchAnswer;
use sb_term_ui::{Options, PromptError, Runner, Target};
use sha2::{Digest as _, Sha256};

/// Tests that write a stand-in program and run it hold this from writing
/// it until its run is over (ETXTBSY otherwise).
use crate::SPAWNS;

/// sb's releases, as the binary has them.
const REPO: GithubRepo = GithubRepo {
    owner: "saltyorg",
    name: "sb-rust",
};

/// The harness's Saltbox host, each checkout on a branch, and a fake
/// GitHub for self-update with nothing scripted yet.
struct World {
    sb: Saltbox,
    host: Host,
    fake: Fake,
    releases: Releases,
    backups: tempfile::TempDir,
    /// The run is interrupted (a SIGTERM recorded) as the migrations
    /// question is answered ([`answered`]).
    interrupt_at_confirm: std::cell::Cell<bool>,
    /// The completion refresh's root (never the host's `/usr` or `/etc`)
    /// and sb's stand-in executable in it.
    completion: tempfile::TempDir,
    /// The refresh is given an executable that isn't there, so it fails.
    broken_completion: std::cell::Cell<bool>,
    /// The physical cores the tag listings see (none: the host's).
    cores: std::cell::Cell<Option<usize>>,
    /// The run is interrupted (Ctrl-C) once every one of these files is
    /// there; the test fails, naming them, if they aren't within 30 s.
    ctrl_c_once: std::cell::RefCell<Vec<PathBuf>>,
    /// Each question asked appends `ask <question>` to this file.
    events: std::cell::RefCell<Option<PathBuf>>,
    /// What the Ctrl-C also waits for on the run's screen once its files
    /// are there (a step's line), 30 s at most; only with
    /// [`World::ctrl_c_once`] set.
    ctrl_c_shown: std::cell::RefCell<Option<String>>,
    /// The run's `lines` are written on its screen too, after what the
    /// runner drew there, as sb writes both on stderr ([`Lines`]).
    lines_on_screen: std::cell::Cell<bool>,
}

impl World {
    fn new(saltbox: &str, sandbox: &str) -> Self {
        let mut sb = Saltbox::new(saltbox, sandbox);
        // The harness's host is the world's: it holds the calls.
        let host = std::mem::replace(&mut sb.host, Host::new());
        let fake = Fake::start().expect("fake GitHub");
        let releases = fake.releases("sb/test").expect("release client");
        Self {
            sb,
            host,
            fake,
            releases,
            backups: tempfile::tempdir().expect("backups"),
            interrupt_at_confirm: std::cell::Cell::new(false),
            completion: completion_root(),
            broken_completion: std::cell::Cell::new(false),
            cores: std::cell::Cell::new(None),
            ctrl_c_once: std::cell::RefCell::new(Vec::new()),
            events: std::cell::RefCell::new(None),
            ctrl_c_shown: std::cell::RefCell::new(None),
            lines_on_screen: std::cell::Cell::new(false),
        }
    }

    fn saltbox(&self) -> PathBuf {
        self.sb.root().to_path_buf()
    }

    fn sandbox(&self) -> PathBuf {
        self.sb.sandbox()
    }

    /// A checkout's branch and `branch.txt`.
    fn branch(path: &Path) -> (String, String) {
        Saltbox::branch(path)
    }

    /// validate-config's settings on the world: its root, the fake's URLs.
    fn settings(&self) -> Settings {
        let (cloudflare_url, dockerhub_url) = self.sb.check_urls();
        Settings {
            root: self.saltbox(),
            sandbox_var: None,
            // No zone files, none of the host's: the world's timezone is
            // `auto`, which reads none.
            zoneinfo: Vec::new(),
            http: http::Http::new(&http::Proxy::Off, Duration::from_secs(10)).expect("http"),
            cloudflare_url,
            dockerhub_url,
            backoff: |_| Duration::ZERO,
        }
    }

    /// The programs the stand-ins saw, in order.
    fn programs(&self) -> Vec<String> {
        self.host
            .calls()
            .iter()
            .map(|call| call.split(' ').next().unwrap_or_default().to_owned())
            .collect()
    }

    /// sb's stand-in executable for the completion refresh, or one that
    /// isn't there when [`World::broken_completion`] is set.
    fn executable(&self) -> PathBuf {
        self.completion
            .path()
            .join(if self.broken_completion.get() {
                "missing"
            } else {
                "opt/sb/sb"
            })
    }

    /// The stand-in `ansible-playbook`, on [`World::cores`] physical cores.
    fn ansible(&self) -> Ansible {
        let ansible = Ansible::with_program(self.host.stand_ins().join("ansible-playbook"));
        match self.cores.get() {
            Some(cores) => {
                ansible.with_listings_at_once(std::num::NonZeroUsize::new(cores).expect("cores"))
            }
            None => ansible,
        }
    }

    /// The Ctrl-C [`World::ctrl_c_once`] asks for, on `shutdown`: pressed
    /// once its files are there, and [`World::ctrl_c_shown`] on `screen`,
    /// by a task of its own, which the run joins: past 30 s, it presses
    /// anyway, so the run ends, then fails the test naming what didn't
    /// come.
    fn ctrl_c(
        &self,
        shutdown: &Shutdown,
        screen: &indicatif::InMemoryTerm,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let waited = self.ctrl_c_once.take();
        let shown = self.ctrl_c_shown.take();
        if waited.is_empty() {
            return None;
        }
        let shutdown = shutdown.clone();
        let screen = screen.clone();
        Some(tokio::spawn(async move {
            let ready = || {
                waited.iter().all(|file| file.exists())
                    && shown
                        .as_ref()
                        .is_none_or(|text| screen.contents().contains(text.as_str()))
            };
            let came = tokio::time::timeout(Duration::from_secs(30), async {
                while !ready() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok();
            shutdown.signalled(2);
            assert!(
                came,
                "the Ctrl-C's wait ran out: files {:?} (there: {:?}), on the screen {shown:?}\n{}",
                waited,
                waited.iter().map(|file| file.exists()).collect::<Vec<_>>(),
                screen.contents()
            );
        }))
    }

    /// update on the world with `args`, `terminal` as term-ui's rule
    /// gives it, the questions answered by `replies` in order (none left:
    /// no terminal; each question's text recorded), self-update as
    /// `self_update` says (none: skipped): the error, the screen and the
    /// shutdown.
    async fn run(
        &self,
        args: &UpdateArgs,
        terminal: Result<(), String>,
        replies: &[bool],
        self_update: Option<SelfUpdate<'_>>,
        disk: &Disk,
    ) -> Ran {
        self.run_migrating(args, terminal, replies, self_update, disk, None)
            .await
    }

    /// [`World::run`], the migrations question answered `migrate` (none:
    /// as with no terminal).
    async fn run_migrating(
        &self,
        args: &UpdateArgs,
        terminal: Result<(), String>,
        replies: &[bool],
        self_update: Option<SelfUpdate<'_>>,
        disk: &Disk,
        migrate: Option<bool>,
    ) -> Ran {
        let root = self.saltbox();
        let paths = [self.sb.tree.root.path().to_path_buf()];
        let python = self.sb.tree.env();
        let ansible = self.ansible();
        let settings = self.settings();
        let completion_paths = Paths::under(self.completion.path());
        let executable = Ok(self.executable());
        let update = Update {
            checkouts: &Checkouts::new(&root, None),
            disk,
            disk_paths: &paths,
            releases: &self.releases,
            self_update,
            args,
            python: &python,
            ansible: &ansible,
            git_at_once: self.cores.get().and_then(std::num::NonZeroUsize::new),
            settings: &settings,
            backups: self.backups.path(),
            // Piped, as the harness's runs are.
            stdout_terminal: false,
            completions: Refresh {
                paths: &completion_paths,
                name: "sb",
                executable: &executable,
            },
        };
        let term = indicatif::InMemoryTerm::new(100, 400);
        let shutdown = self_update.map_or_else(Shutdown::new, |update| update.shutdown.clone());
        let pressed = self.ctrl_c(&shutdown, &term);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&asked);
        let mut replies = replies.iter().copied();
        let events = self.events.borrow().clone();
        let ask = move |shown: &str, question: &str, flag: &'static str| {
            record
                .lock()
                .expect("asked")
                .push(format!("{shown} | {question}"));
            if let Some(events) = &events {
                append(events, &format!("ask {question}"));
            }
            replies.next().ok_or_else(|| PromptError::NoTerminal {
                question: question.to_owned(),
                reason: "no terminal".to_owned(),
                flag,
            })
        };
        let screen = term.clone();
        let runner = || {
            let options = Options {
                target: Target::InMemory {
                    term: screen.clone(),
                    colour: false,
                },
            };
            Runner::start("sb update", &shutdown, None, options)
        };
        let confirmed = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&confirmed);
        let interrupt = self.interrupt_at_confirm.get().then(|| shutdown.clone());
        let confirm = move |question: &str, _table: &str| {
            record.lock().expect("confirmed").push(question.to_owned());
            answered(question, interrupt.as_ref(), migrate)
        };
        let mut lines = Lines {
            kept: Vec::new(),
            screen: self.lines_on_screen.get().then(|| term.clone()),
        };
        let result = update::run(
            &update, terminal, ask, confirm, runner, &shutdown, &mut lines,
        )
        .await;
        joined(pressed).await;
        let asked = asked.lock().expect("asked").clone();
        let confirmed = confirmed.lock().expect("confirmed").clone();
        Ran {
            error: result.as_ref().err().map(|err| format!("{err:#}")),
            block: result.err().map(|err| {
                sb_cli_core::exit::error_block(
                    err.as_ref(),
                    Some("POINTER"),
                    &sb_cli_core::theme::Theme::plain(),
                )
            }),
            screen: term.contents(),
            requested: shutdown.requested(),
            asked,
            confirmed,
            lines: String::from_utf8_lossy(&lines.kept).into_owned(),
        }
    }
}

/// The migrations question's answer in the harness: with `interrupt`, a
/// SIGTERM recorded as it is answered; then `migrate`, else, with
/// `interrupt`, interrupted (term-ui's confirm when a signal ends the
/// wait), else as with no terminal.
fn answered(
    question: &str,
    interrupt: Option<&Shutdown>,
    migrate: Option<bool>,
) -> Result<bool, PromptError> {
    if let Some(shutdown) = interrupt {
        shutdown.signalled(15);
        if migrate.is_none() {
            return Err(PromptError::Interrupted);
        }
    }
    migrate.ok_or_else(|| PromptError::NoTerminal {
        question: question.to_owned(),
        reason: "no terminal".to_owned(),
        flag: "--migrations",
    })
}

/// A run's `lines`: every byte kept, and, with `screen`, written on the
/// run's screen as well, where they land wherever the runner has left
/// the cursor, as on sb's stderr. `InMemoryTerm` has no `io::Write`, only
/// `TermLike` (<https://docs.rs/indicatif/0.18.6/indicatif/struct.InMemoryTerm.html>),
/// and its vt100 needs `\r\n` to start a line.
struct Lines {
    kept: Vec<u8>,
    screen: Option<indicatif::InMemoryTerm>,
}

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use indicatif::TermLike as _;
        self.kept.extend_from_slice(buf);
        if let Some(screen) = &self.screen {
            screen.write_str(&String::from_utf8_lossy(buf).replace('\n', "\r\n"))?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The Ctrl-C's task ([`World::ctrl_c`]) joined: its failure fails the
/// test with the helper's own message, as it wrote it.
async fn joined(pressed: Option<tokio::task::JoinHandle<()>>) {
    if let Some(pressed) = pressed
        && let Err(err) = pressed.await
    {
        match err.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(err) => panic!("the Ctrl-C's task: {err}"),
        }
    }
}

/// What a run left: the migrations question asked (`confirmed`) and the
/// lines the migrations wrote besides.
struct Ran {
    error: Option<String>,
    /// cli-core's error block for the error, with `POINTER` as the log's.
    block: Option<String>,
    screen: String,
    requested: Option<u8>,
    asked: Vec<String>,
    confirmed: Vec<String>,
    lines: String,
}

/// bash and bash-completion's loader under the completion root `root`,
/// so the refresh writes bash's file there.
fn bash_stand_in(root: &std::path::Path) {
    for (path, text) in [
        ("usr/bin/bash", "#!/bin/sh\nexit 0\n"),
        ("usr/share/bash-completion/bash_completion", ""),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        sb_cli_core::testing::write_program(&path, text);
    }
}

/// A completion root holding sb's stand-in executable and nothing else
/// (no shell, so the refresh checks each and writes nothing).
fn completion_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("completion root");
    let sb = dir.path().join("opt/sb/sb");
    std::fs::create_dir_all(sb.parent().expect("parent")).expect("dirs");
    sb_cli_core::testing::write_program(&sb, "#!/bin/sh\n");
    dir
}

/// The flags as clap parses them from `args`.
fn args(args: &[&str]) -> UpdateArgs {
    use clap::Parser as _;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: UpdateArgs,
    }
    Cli::try_parse_from([&["sb"], args].concat())
        .expect("parses")
        .args
}

/// Every filesystem with plenty free.
const ROOMY: Stats = Stats {
    blocks: 1 << 30,
    bavail: 1 << 29,
    frsize: 4096,
    fsid: 1,
};

/// A filesystem with 1 GiB free.
const FULL: Stats = Stats {
    blocks: 1 << 22,
    bavail: (1 << 30) / 4096,
    frsize: 4096,
    fsid: 1,
};

/// host's disk checks, every filesystem with plenty free.
fn roomy() -> Disk {
    Disk::new().with_statvfs(|_| Ok(ROOMY))
}

/// host's disk checks, every filesystem with 1 GiB free.
fn full() -> Disk {
    Disk::new().with_statvfs(|_| Ok(FULL))
}

/// The labels' positions on the screen, which must rise.
fn in_order(screen: &str, labels: &[&str]) {
    let mut at = 0;
    for label in labels {
        let found = screen[at..]
            .find(label)
            .unwrap_or_else(|| panic!("{label} after {at}:\n{screen}"));
        at += found + label.len();
    }
}

#[test]
fn the_flags_are_sb_gos_and_migrations() {
    let parsed = args(&[]);
    assert_eq!(parsed.branch_flags.answer(), None);
    assert!(!parsed.skip_self_update);
    assert_eq!(parsed.migrations, None);
    let parsed = args(&[
        "--reset-branch",
        "--skip-self-update",
        "--migrations",
        "skip",
    ]);
    assert_eq!(parsed.branch_flags.answer(), Some(BranchAnswer::Reset));
    assert!(parsed.skip_self_update);
    assert_eq!(parsed.migrations, Some(Migrations::Skip));
    assert_eq!(
        args(&["--migrations", "run"]).migrations,
        Some(Migrations::Run)
    );
}

/// The up-front check: on a terminal nothing is needed; without one,
/// `--migrations` always, and a branch flag when a checkout is off
/// master, each named with why, in one error.
#[test]
fn without_a_terminal_each_missing_flag_is_named() {
    let none = Some("no terminal (os error 6)");
    let off = [("Saltbox", "develop")];
    assert_eq!(update::missing_answers(None, &off, None, None, &[]), Ok(()));
    assert_eq!(
        update::missing_answers(none, &[], None, Some(Migrations::Skip), &[]),
        Ok(())
    );
    assert_eq!(
        update::missing_answers(
            none,
            &off,
            Some(BranchAnswer::Keep),
            Some(Migrations::Run),
            &[]
        ),
        Ok(())
    );
    // A branch flag given, `--migrations` missing: only it is named.
    let err = update::missing_answers(none, &off, Some(BranchAnswer::Reset), None, &[])
        .expect_err("migrations only");
    assert!(err.contains("--migrations"), "{err}");
    assert!(!err.contains("--keep-branch"), "{err}");
    let err = update::missing_answers(none, &[], None, None, &[]).expect_err("migrations");
    assert!(err.contains("no terminal (os error 6)"), "{err}");
    assert!(
        err.contains("--migrations run or --migrations skip"),
        "{err}"
    );
    assert!(!err.contains("--keep-branch"), "{err}");
    let err =
        update::missing_answers(none, &off, None, Some(Migrations::Skip), &[]).expect_err("branch");
    assert!(
        err.contains(
            "--keep-branch or --reset-branch (Saltbox is on branch 'develop', not 'master')"
        ),
        "{err}"
    );
    assert!(!err.contains("--migrations"), "{err}");
    let both = [("Saltbox", "develop"), ("Sandbox", "feature")];
    let err = update::missing_answers(none, &both, None, None, &[]).expect_err("both");
    assert!(err.contains("Saltbox is on branch 'develop'"), "{err}");
    assert!(err.contains("Sandbox is on branch 'feature'"), "{err}");
    assert!(err.contains("--migrations"), "{err}");
    // Local changes (decision 40): the checkout and its counts, and both
    // flags that answer them, after the others.
    let dirty = [("Saltbox", "1 tracked change".to_owned())];
    let err = update::missing_answers(none, &[], None, Some(Migrations::Skip), &dirty)
        .expect_err("dirty");
    assert_eq!(
        err,
        "can't ask sb update's questions: no terminal (os error 6); answer them with \
         --discard-local or --skip-git (Saltbox has 1 tracked change that the update would \
         discard)"
    );
    assert_eq!(
        update::missing_answers(None, &[], None, None, &dirty),
        Ok(())
    );
}

/// The flags every piped run gives but `--skip-self-update`'s choice.
const PIPED: [&str; 4] = [
    "--reset-branch",
    "--migrations",
    "skip",
    "--skip-self-update",
];

/// Without a terminal and with every flag, sb-go's order but the tags
/// and apt (no refresh of its own, decision 49): Saltbox reset to
/// master and its runtime (deadsnakes, venv, fact); the config
/// permissions; Sandbox reset; then both tags caches rebuilt, top-level
/// steps after Sandbox's (decision 46); the announcements;
/// validate-config's checks, each file validated.
#[tokio::test]
async fn piped_with_every_flag_every_step_runs_in_order() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "develop");
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "├── ✓ Saltbox and Sandbox updated",
            "Saltbox: Currently on branch 'develop'",
            "Sandbox: Currently on branch 'develop'",
            "│   ├── ✓ Saltbox repository updated (master)",
            "│   ├── ✓ Sandbox repository updated (master)",
            "Checking for old deadsnakes Python packages",
            "Ansible virtual environment ready",
            "saltbox.fact is ready",
            "├── ✓ Saltbox configuration permissions secured",
            "├── ✓ Updating Saltbox tags cache",
            "├── ✓ Updating Sandbox tags cache",
            "Checked for new announcements",
            "Saltbox configuration validated",
            "Validated accounts.yml",
            "Validated settings.yml",
            // The completion refresh last (ops spec, step 12; M87).
            "Shell completions checked",
            "Shell completions refreshed",
            "Bash completion checked",
            "Zsh completion checked",
            "Fish completion checked",
        ],
    );
    assert!(!ran.screen.contains("refresh failed"), "{}", ran.screen);
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    assert_eq!(ran.requested, None);
    assert_eq!(
        World::branch(&world.saltbox()),
        ("master".into(), "master".into())
    );
    assert_eq!(
        World::branch(&world.sandbox()),
        ("master".into(), "master".into())
    );
    assert_eq!(
        world.programs(),
        ["ansible-playbook", "ansible-playbook"],
        "{:?}",
        world.host.calls()
    );
    // Both entries cached, at each checkout's new HEAD.
    let cache = TagCache::load(&world.saltbox());
    for (checkout, path) in [
        (Checkout::Saltbox, world.saltbox()),
        (Checkout::Sandbox, world.sandbox()),
    ] {
        let head = sb_ops::testing::git(&path, &["rev-parse", "HEAD"]);
        let entry = cache
            .entry(&Checkouts::new(&world.saltbox(), None).playbooks(checkout))
            .expect("cached");
        assert_eq!(entry.commit, head, "{checkout:?}");
        assert!(entry.tags.contains(&"plex".to_owned()), "{checkout:?}");
    }
    // The config files are 0600 (secure_existing_configs).
    let mode = std::fs::metadata(world.saltbox().join("accounts.yml"))
        .expect("accounts")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// A run refreshes no apt lists (ops decision 49, the maintainer
/// 2026-11-23): no "Updating apt package cache" step, and neither the
/// host's apt-get nor the runtime's runs; the runtime installs nothing
/// with apt (libpq-dev dropped, 2026-11-21).
#[tokio::test]
async fn a_run_refreshes_no_apt_lists() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    for absent in [
        "native Python build prerequisites",
        "Updating apt package cache",
        "Refreshing apt package lists",
    ] {
        assert!(!ran.screen.contains(absent), "{absent}:\n{}", ran.screen);
    }
    let host_apt: Vec<String> = world
        .host
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("apt-get"))
        .collect();
    assert_eq!(host_apt, Vec::<String>::new());
    let tree_apt: Vec<String> = world
        .sb
        .tree
        .calls_made()
        .into_iter()
        .filter(|call| call.contains("apt-get"))
        .collect();
    assert_eq!(tree_apt, Vec::<String>::new());
}

/// On 22.04 with a deadsnakes source, the runtime's cleanup still moves
/// it aside and refreshes the lists, the one `apt-get update` an update
/// runs (ops decision 49; python-env, "Deadsnakes cleanup").
#[tokio::test]
async fn the_deadsnakes_cleanup_still_refreshes_the_lists() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.sb.tree.release("22.04");
    let ppa = "deb https://ppa.launchpadcontent.net/deadsnakes/ppa/ubuntu jammy main\n";
    std::fs::write(world.sb.tree.sources_d().join("ppa.list"), ppa).expect("write");
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen
            .contains("Moved 1 deadsnakes repository files to "),
        "{}",
        ran.screen
    );
    assert!(
        !ran.screen.contains("Updating apt package cache"),
        "{}",
        ran.screen
    );
    let updates: Vec<String> = world
        .sb
        .tree
        .calls_made()
        .into_iter()
        .filter(|call| call.contains("/stand-ins/apt-get ") && call.ends_with(" update"))
        .collect();
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert!(
        !world
            .host
            .calls()
            .iter()
            .any(|call| call.starts_with("apt-get")),
        "{:?}",
        world.host.calls()
    );
}

/// Nothing moved and both caches hold tags: no listing runs (sb-go's
/// rule, the commit unchanged and the entry there).
#[tokio::test]
async fn the_tags_are_kept_when_nothing_moved() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let listed = |world: &World| {
        world
            .programs()
            .iter()
            .filter(|program| *program == "ansible-playbook")
            .count()
    };
    assert_eq!(listed(&world), 2);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(listed(&world), 2, "{:?}", world.host.calls());
    assert!(!ran.screen.contains("tags cache"), "{}", ran.screen);
}

/// The tag listings the stand-in saw for `playbook` (`saltbox.yml`).
fn listings(world: &World, playbook: &str) -> usize {
    world
        .host
        .calls()
        .iter()
        .filter(|call| call.starts_with(&format!("ansible-playbook {playbook} ")))
        .filter(|call| call.contains("--list-tags"))
        .count()
}

/// A checkout left as it is (decision 41) is listed on every run, even
/// with a valid entry for its unmoved HEAD: its roles may have changed
/// by hand, and the new entry holds the tags of the files now there.
#[tokio::test]
async fn a_checkout_left_as_it_is_is_listed_on_every_run() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let head = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    let repo = Checkouts::new(&world.saltbox(), None).playbooks(Checkout::Saltbox);
    let fresh = || TagCache::load(&world.saltbox()).fresh(&repo, &head);
    let keep = args(&["--skip-git", "--skip-self-update"]);
    let ran = world
        .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        fresh().is_some_and(|tags| !tags.is_empty()),
        "{}",
        ran.screen
    );
    let saltbox = listings(&world, "saltbox.yml");
    std::fs::write(world.saltbox().join("tags.txt"), "edited-by-hand").expect("local tags");
    let ran = world
        .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(listings(&world, "saltbox.yml"), saltbox + 1);
    assert_eq!(fresh().expect("cached"), ["edited-by-hand"]);
    assert!(!ran.lines.contains("edited-by-hand"), "{}", ran.lines);
}

/// Local changes discarded at the same HEAD (step 9a): a run that left
/// the checkout as it is cached the tags of its local files under HEAD's
/// commit; the discard removes them, so its run lists again, once, and
/// callers get the tags of the files now there. Sandbox, clean and
/// unmoved, keeps its entry and isn't listed.
#[tokio::test]
async fn local_changes_discarded_at_the_same_head_are_listed_again() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let tags = world.saltbox().join("tags.txt");
    std::fs::write(&tags, "local-only").expect("local tags");
    let head = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    let repo = Checkouts::new(&world.saltbox(), None).playbooks(Checkout::Saltbox);
    let fresh = || TagCache::load(&world.saltbox()).fresh(&repo, &head);
    let keep = args(&["--skip-git", "--skip-self-update"]);
    let ran = world
        .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(fresh().expect("cached"), ["local-only"]);
    let (saltbox, sandbox) = (
        listings(&world, "saltbox.yml"),
        listings(&world, "sandbox.yml"),
    );
    let reset = args(&[
        "--discard-local",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&reset, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(!tags.exists());
    assert_eq!(
        sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]),
        head
    );
    assert_eq!(
        fresh().expect("cached"),
        DEFAULT_TAGS.split(", ").collect::<Vec<_>>(),
        "{}",
        ran.screen
    );
    assert_eq!(listings(&world, "saltbox.yml"), saltbox + 1);
    assert_eq!(listings(&world, "sandbox.yml"), sandbox);
}

/// Local changes discarded with a pull that moves HEAD: the old entry,
/// cached from the local files under the old commit, isn't compared, so
/// its local tag isn't shown as one the pull removed; the range only.
#[tokio::test]
async fn a_discard_that_moves_head_compares_no_old_tags() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    std::fs::write(world.saltbox().join("tags.txt"), "local-only").expect("local tags");
    let keep = args(&["--skip-git", "--skip-self-update"]);
    let ran = world
        .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let old = short(&world.saltbox());
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit("upstream.txt", "new\n");
    let reset = args(&[
        "--discard-local",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&reset, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.lines.contains(&format!(
            "\nSaltbox  {old} → {}\nSandbox  ",
            short(&world.saltbox())
        )),
        "{}",
        ran.lines
    );
    assert!(!ran.lines.contains("local-only"), "{}", ran.lines);
}

/// The same discard, its listing failing: the old entry, the local
/// files' tags, is no longer offered as valid for HEAD.
#[tokio::test]
async fn a_failed_listing_after_a_discard_leaves_no_old_entry() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    std::fs::write(world.saltbox().join("tags.txt"), "local-only").expect("local tags");
    let head = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    let repo = Checkouts::new(&world.saltbox(), None).playbooks(Checkout::Saltbox);
    let fresh = || TagCache::load(&world.saltbox()).fresh(&repo, &head);
    let keep = args(&["--skip-git", "--skip-self-update"]);
    let ran = world
        .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(fresh().expect("cached"), ["local-only"]);
    world.host.fail("ansible-playbook");
    let reset = args(&[
        "--discard-local",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&reset, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.screen.contains("✗ Updating Saltbox tags cache"),
        "{}",
        ran.screen
    );
    assert_eq!(fresh(), None);
}

/// Saltbox's local changes discarded while Sandbox's git phase fails, in
/// turn and at once: Saltbox's entry, the local files' tags, is gone
/// from the file right after the failed run, and a clean retry at the
/// same HEAD lists the checkout's own tags.
#[tokio::test]
async fn a_discard_in_a_run_that_fails_leaves_no_old_entry() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let world = World::new("master", "master");
        world.cores.set(Some(cores));
        let tags = world.saltbox().join("tags.txt");
        std::fs::write(&tags, "local-only").expect("local tags");
        let head = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
        let repo = Checkouts::new(&world.saltbox(), None).playbooks(Checkout::Saltbox);
        let fresh = || TagCache::load(&world.saltbox()).fresh(&repo, &head);
        let keep = args(&["--skip-git", "--skip-self-update"]);
        let ran = world
            .run(&keep, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(ran.error, None, "{}", ran.screen);
        assert_eq!(fresh().expect("cached"), ["local-only"]);
        let sandbox = world.sandbox();
        let url = sb_ops::testing::git(&sandbox, &["remote", "get-url", "origin"]);
        let missing = world.sb.tree.root.path().join("unavailable.git");
        let unavailable = format!("file://{}", missing.display());
        let _ = sb_ops::testing::git(&sandbox, &["remote", "set-url", "origin", &unavailable]);
        let reset = args(&[
            "--discard-local",
            "--migrations",
            "skip",
            "--skip-self-update",
        ]);
        let ran = world
            .run(&reset, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert!(!tags.exists(), "{cores}: {}", ran.screen);
        assert_eq!(fresh(), None, "{cores}: {}", ran.screen);
        let _ = sb_ops::testing::git(&sandbox, &["remote", "set-url", "origin", &url]);
        let ran = world
            .run(&reset, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(ran.error, None, "{cores}: {}", ran.screen);
        assert_eq!(
            sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]),
            head
        );
        assert_eq!(
            fresh().expect("cached"),
            DEFAULT_TAGS.split(", ").collect::<Vec<_>>(),
            "{cores}: {}",
            ran.screen
        );
    }
}

/// An announcement the pull brings is new (ops spec, "Announcements"); an
/// announcements file that can't be loaded is a warning naming it, that
/// checkout's announcements skipped, the update completing (decision 23).
#[tokio::test]
async fn new_announcements_are_found_and_a_broken_file_only_warns() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let entry = "- date: '2026-11-01'\n  title: Old\n  message: Seen before\n";
    for remote in [&world.sb.saltbox_remote, &world.sb.sandbox_remote] {
        let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
        remote.commit("announcements.yml", &format!("announcements:\n{entry}"));
    }
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    // No file before the pull: the first one's entries are all new.
    assert!(
        ran.screen.contains("Displaying new announcements"),
        "{}",
        ran.screen
    );

    // Nothing new upstream: nothing displayed.
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(
        !ran.screen.contains("Displaying new announcements"),
        "{}",
        ran.screen
    );

    // A broken Sandbox file upstream: a warning naming it, Saltbox's new one
    // still found.
    world
        .sb
        .sandbox_remote
        .commit("announcements.yml", "announcements: [unclosed\n");
    world.sb.saltbox_remote.commit(
        "announcements.yml",
        &format!("announcements:\n{entry}- date: '2026-11-17'\n  title: New\n  message: Fresh\n"),
    );
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let path = world.sandbox().join("announcements.yml");
    assert!(
        ran.screen.contains(&format!(
            "Sandbox announcements skipped: error loading after announcement file '{}'",
            path.display()
        )),
        "{}",
        ran.screen
    );
    assert!(
        ran.screen.contains("Displaying new announcements"),
        "{}",
        ran.screen
    );
    assert!(
        ran.screen.contains("Saltbox configuration validated"),
        "{}",
        ran.screen
    );

    // The broken file is now Sandbox's before: the same warning, for the
    // file before the pull.
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen.contains(&format!(
            "Sandbox announcements skipped: error loading before announcement file '{}'",
            path.display()
        )),
        "{}",
        ran.screen
    );
}

/// Validation's issues show exactly as validate-config shows them: the
/// same lines as sb-config's own run on the same root.
#[tokio::test]
async fn validation_shows_issues_as_validate_config_does() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    std::fs::write(
        world.saltbox().join("hetzner_vlan.yml"),
        "hetzner:\n  vlan_id: not-a-number\n  unknown: 1\n",
    )
    .expect("break hetzner_vlan.yml");
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    let validation = |screen: &str| -> Vec<String> {
        let start = screen
            .find("Validating Saltbox configuration")
            .expect("the validation step");
        // The spaces before each time collapsed: update's time column is
        // its whole tree's (term-ui decision 14), validate-config's its own.
        screen[start..]
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect()
    };
    // validate-config's own run on the same root.
    let term = indicatif::InMemoryTerm::new(100, 400);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut runner = Runner::start("sb validate-config", &shutdown, None, options);
    let _ = sb_config::run::run(&mut runner, &world.settings(), world.backups.path()).await;
    runner.finish();
    // Both runners draw to memory, whose clock term-ui freezes: their
    // timings are the same.
    // The completion refresh follows validation in update's tree (step
    // 12), so validation's lines there stop at it and carry one more
    // level of the tree's line ("│ ") than validate-config's own.
    let ours: Vec<String> = validation(&ran.screen)
        .into_iter()
        .take_while(|line| !line.contains("Shell completions checked"))
        .enumerate()
        .map(|(n, line)| {
            if n == 0 {
                return line;
            }
            line.strip_prefix("│ ")
                .unwrap_or_else(|| panic!("one level in: {line:?}"))
                .to_owned()
        })
        .collect();
    let theirs = validation(&term.contents());
    assert!(
        ours.iter().any(|line| line.contains("hetzner_vlan.yml")),
        "{ours:#?}"
    );
    assert_eq!(ours, theirs);
}

/// A failed validation still refreshes completion before the run ends
/// with validation's error (ops spec, step 12): a host just moved from
/// sb-go gets sb's completion files even when its configuration fails
/// sb's checks, where sb-go's update returned before its refresh.
#[tokio::test]
async fn a_failed_validation_still_refreshes_completion() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    std::fs::write(
        world.saltbox().join("hetzner_vlan.yml"),
        "hetzner:\n  vlan_id: not-a-number\n",
    )
    .expect("break hetzner_vlan.yml");
    let root = world.completion.path();
    bash_stand_in(root);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    let error = ran.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("error validating Saltbox configuration"),
        "{error}\n{}",
        ran.screen
    );
    in_order(
        &ran.screen,
        &[
            "Validating Saltbox configuration",
            "Shell completions checked",
        ],
    );
    assert!(
        root.join("usr/local/share/bash-completion/completions/sb.bash")
            .is_file(),
        "{}",
        ran.screen
    );
}

/// A completion refresh that fails is a warning, never update's failure
/// (ops spec, step 12; sb-go's `runner.Warning`).
#[tokio::test]
async fn a_failed_completion_refresh_only_warns() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.broken_completion.set(true);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "Saltbox configuration validated",
            "Shell completions checked",
            "! Shell completion refresh failed: resolve completion executable: ",
        ],
    );
}

/// With a shell there, the refresh writes its file under the completion
/// root (the test's, never the host's).
#[tokio::test]
async fn the_completion_refresh_writes_each_installed_shells_file() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let root = world.completion.path();
    bash_stand_in(root);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        root.join("usr/local/share/bash-completion/completions/sb.bash")
            .is_file(),
        "{}",
        ran.screen
    );
}

/// `--keep-branch`: each checkout updates its own branch, with repo's
/// notices; on a terminal with no flag, each question is asked, Saltbox's
/// first, after its current branch is shown.
#[tokio::test]
async fn the_branch_questions_follow_the_flags_or_are_asked() {
    let _spawns = SPAWNS.lock().await;
    let disk = roomy();
    let world = World::new("develop", "develop");
    let flags = args(&[
        "--keep-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &disk)
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen
            .contains("Saltbox: Updating the current branch 'develop'"),
        "{}",
        ran.screen
    );
    assert!(
        ran.screen.contains("Sandbox repository updated (develop)"),
        "{}",
        ran.screen
    );
    assert_eq!(
        World::branch(&world.saltbox()),
        ("develop".into(), "develop".into())
    );

    let world = World::new("develop", "master");
    let flags = args(&["--skip-self-update"]);
    let ran = world.run(&flags, Ok(()), &[true], None, &disk).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(
        ran.asked,
        [
            "Saltbox: Currently on branch 'develop' | Saltbox: Do you want to reset to the 'master' branch?"
        ]
    );
    assert_eq!(
        World::branch(&world.saltbox()),
        ("master".into(), "master".into())
    );
    // Shown with the question, the current branch isn't noted again.
    assert!(
        !ran.screen.contains("Currently on branch"),
        "{}",
        ran.screen
    );
}

/// Refused before anything: no terminal and a missing flag, too little
/// disk space, a checkout that isn't there; nothing ran, nothing changed.
#[tokio::test]
async fn refusals_come_before_any_step() {
    let _spawns = SPAWNS.lock().await;
    let roomy_disk = roomy();
    let world = World::new("develop", "master");
    let ran = world
        .run(
            &args(&["--skip-self-update"]),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy_disk,
        )
        .await;
    let error = ran.error.expect("missing flags");
    assert!(error.contains("--keep-branch or --reset-branch"), "{error}");
    assert!(error.contains("--migrations"), "{error}");
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
    assert_eq!(
        World::branch(&world.saltbox()),
        ("develop".into(), "develop".into())
    );
    assert!(!ran.screen.contains("Updating"), "{}", ran.screen);

    let full_disk = full();
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world.run(&flags, Ok(()), &[], None, &full_disk).await;
    let error = ran.error.expect("disk");
    assert!(error.contains("INSUFFICIENT DISK SPACE"), "{error}");
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
}

/// A checkout that isn't there fails its own step, after the other
/// checkout, as sb-go's `requireDirectory` does; it isn't asked
/// about up front.
#[tokio::test]
async fn a_missing_checkout_fails_its_own_step() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "develop");
    std::fs::remove_dir_all(world.sandbox()).expect("remove sandbox");
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world.run(&flags, Ok(()), &[], None, &roomy()).await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "✗ Saltbox and Sandbox update",
            "error updating Sandbox",
            "inspect required directory",
            "Saltbox repository updated (master)",
        ],
    );
    assert_eq!(
        World::branch(&world.saltbox()),
        ("master".into(), "master".into())
    );
}

/// On a terminal with both checkouts off master: Saltbox's question, then
/// Sandbox's, each after its current branch, before any step; a no keeps
/// the branch, noted under its step; a question that can't be answered
/// (Ctrl-C, no terminal) ends the run before any step, nothing changed.
#[tokio::test]
async fn both_questions_are_asked_in_order_before_any_step() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "develop");
    let flags = args(&["--skip-self-update"]);
    let ran = world
        .run(&flags, Ok(()), &[true, false], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(
        ran.asked,
        [
            "Saltbox: Currently on branch 'develop' | Saltbox: Do you want to reset to the 'master' branch?",
            "Sandbox: Currently on branch 'develop' | Sandbox: Do you want to reset to the 'master' branch?",
        ]
    );
    assert_eq!(
        World::branch(&world.saltbox()),
        ("master".into(), "master".into())
    );
    assert_eq!(
        World::branch(&world.sandbox()),
        ("develop".into(), "develop".into())
    );
    // Each answer is a notice under its step (ops decision 39).
    in_order(
        &ran.screen,
        &[
            "Saltbox and Sandbox updated",
            "› Saltbox: Reset from branch 'develop' to 'master' (your answer)",
            "› Sandbox: Kept branch 'develop' (your answer)",
        ],
    );

    let world = World::new("develop", "develop");
    let ran = world.run(&flags, Ok(()), &[true], None, &roomy()).await;
    let error = ran.error.expect("Sandbox's question unanswered");
    assert!(error.starts_with("error updating Sandbox"), "{error}");
    assert_eq!(ran.asked.len(), 2, "{:?}", ran.asked);
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
    assert_eq!(
        World::branch(&world.saltbox()),
        ("develop".into(), "develop".into())
    );
    assert!(!ran.screen.contains("Updating"), "{}", ran.screen);
}

/// A failing `apt-get update` no longer fails the update (ops decision
/// 48): neither update nor its runtime runs one where no deadsnakes
/// source is left, so a broken apt source stops nothing. The binary's
/// run with every apt-get on `PATH` failing is crates/sb/tests/update.rs.
#[tokio::test]
async fn a_failing_apt_get_does_not_stop_the_update() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "develop");
    world.sb.tree.fail("apt-get-update");
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world.run(&flags, Ok(()), &[], None, &roomy()).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        !ran.screen.contains("error updating apt cache"),
        "{}",
        ran.screen
    );
    assert!(
        ran.screen.contains("Saltbox and Sandbox updated"),
        "{}",
        ran.screen
    );
    assert_eq!(
        World::branch(&world.saltbox()),
        ("master".into(), "master".into())
    );
}

/// Self-update inside update: a replaced sb ends the run with exit 0 (a
/// requested 0) before either checkout, and the "Re-run" warning is the
/// run's closing line, once, after the tree's last line and not inside
/// the tree (ops decision 51); a build with self-update off warns and
/// goes on.
#[tokio::test]
async fn self_update_replaced_ends_the_run_with_exit_0() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.lines_on_screen.set(true);
    let body = stand_in("99.0.0");
    let asset = sb_release::asset_name(Channel::Release).expect("an architecture with an asset");
    let path = format!("/saltyorg/sb-rust/releases/download/v99.0.0/{asset}");
    world.fake.script(
        "/version",
        Answer::json(format!(
            r#"[{{"tag_name":"v99.0.0","draft":false,"prerelease":false,"assets":[{{"name":"{asset}","size":{},"digest":"sha256:{}","browser_download_url":"{}{path}"}}]}}]"#,
            body.len(),
            hex::encode(Sha256::digest(&body)),
            world.fake.url()
        )),
    );
    world.fake.script(&path, Answer::new(200, body.clone()));
    let target = world.backups.path().join("sb");
    std::fs::write(&target, b"old sb").expect("target");
    let released = BuildInfo::from_env("0.1.0", Some("1.0.0"), Some("abc1234"), Channel::Release);
    let shutdown = Shutdown::new();
    let replace = SelfUpdate {
        repo: REPO,
        build: &released,
        target: &target,
        yes: true,
        force: false,
        switch_to: None,
        shutdown: &shutdown,
    };
    let flags = args(&["--reset-branch", "--migrations", "skip"]);
    let ran = world
        .run(
            &flags,
            Err("piped".to_owned()),
            &[],
            Some(replace),
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(ran.requested, Some(0));
    // A blank line, then the warning: all that follows the tree, plain
    // (no colour here: the theme is cli-core's plain one; on a terminal,
    // anstream's stderr keeps Warn's colour, update's unit test).
    assert_eq!(
        ran.lines, "\n! Re-run the update command to update Saltbox\n",
        "{}",
        ran.screen
    );
    // On the screen: once, as the last line, a blank line between it and
    // the tree's last line (the install's last sub-step).
    let shown: Vec<&str> = ran.screen.trim_end().lines().map(str::trim_end).collect();
    assert_eq!(ran.screen.matches("Re-run").count(), 1, "{}", ran.screen);
    let [.., tree_end, blank, last] = shown.as_slice() else {
        panic!("{}", ran.screen)
    };
    assert!(
        tree_end.starts_with("    ╰── ✓ Installed")
            && blank.is_empty()
            && *last == "! Re-run the update command to update Saltbox",
        "{}",
        ran.screen
    );
    // The step keeps its own notice.
    assert!(
        ran.screen
            .contains("Successfully updated sb CLI to version: 99.0.0"),
        "{}",
        ran.screen
    );
    assert_eq!(std::fs::read(&target).expect("target"), body);
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
    assert!(
        !ran.screen.contains("Saltbox and Sandbox"),
        "{}",
        ran.screen
    );

    let world = World::new("master", "master");
    let raw = BuildInfo::from_env("0.1.0", None, None, Channel::Release);
    let shutdown = Shutdown::new();
    let off = SelfUpdate {
        build: &raw,
        shutdown: &shutdown,
        ..replace
    };
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], Some(off), &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(ran.requested, None);
    in_order(
        &ran.screen,
        &[
            "Self-update is disabled in this build",
            "Saltbox and Sandbox updated",
            "Saltbox repository updated",
            "Sandbox repository updated",
        ],
    );
}

/// Two announcements upstream asking for migrations, Sandbox's the older;
/// the stand-in ansible-playbook lists tags as before, and for a run by
/// tag records its working directory in `cwd`, failing when `fail` is
/// there.
fn migrations_world() -> (World, PathBuf, PathBuf) {
    let world = World::new("master", "master");
    for (remote, tag, date) in [
        (&world.sb.saltbox_remote, "migrate-a", "2026-11-02"),
        (&world.sb.sandbox_remote, "migrate-b", "2026-11-01"),
    ] {
        let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
        remote.commit(
            "announcements.yml",
            &format!(
                "announcements:\n- date: '{date}'\n  title: Moved\n  message: Run it\n  migration:\n    required: true\n    tag: {tag}\n"
            ),
        );
    }
    let cwd = world.sb.tree.root.path().join("migration-cwd");
    let fail = world.sb.tree.root.path().join("migration-fail");
    let _ = world.host.stand_in(
        "ansible-playbook",
        &format!(
            "case \"$*\" in\n*--list-tags*) cat <<'LIST'\n{}LIST\n;;\n*) pwd >> '{}'\n[ -e '{}' ] && exit 2\nexit 0 ;;\nesac",
            sb_ops::testing::LIST_TAGS,
            cwd.display(),
            fail.display()
        ),
    );
    (world, cwd, fail)
}

/// The runs by tag the stand-in saw.
fn tag_runs(world: &World) -> Vec<String> {
    world
        .host
        .calls()
        .into_iter()
        .filter(|call| call.contains("--tags"))
        .collect()
}

/// `--migrations run`: every migration, by date (Sandbox's first), each
/// its tag in its own checkout, between sb-go's lines; validation after.
#[tokio::test]
async fn migrations_run_by_date_each_in_its_checkout() {
    let _spawns = SPAWNS.lock().await;
    let (world, cwd, _) = migrations_world();
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "run",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}{}", ran.screen, ran.lines);
    assert_eq!(
        tag_runs(&world),
        [
            "ansible-playbook sandbox.yml --become --tags migrate-b",
            "ansible-playbook saltbox.yml --become --tags migrate-a"
        ]
    );
    let dirs = std::fs::read_to_string(&cwd).expect("cwd");
    assert_eq!(
        dirs.lines().collect::<Vec<_>>(),
        [
            world.sandbox().display().to_string(),
            world.saltbox().display().to_string()
        ]
    );
    in_order(
        &ran.lines,
        &[
            "Starting migration execution",
            "Running migration 'migrate-b' for Sandbox repository",
            "Running migration 'migrate-a' for Saltbox repository",
            "All migrations completed successfully",
        ],
    );
    assert!(ran.confirmed.is_empty(), "{:?}", ran.confirmed);
    assert!(
        ran.screen.contains("Saltbox configuration validated"),
        "{}",
        ran.screen
    );
}

/// `--migrations skip`, or no on the terminal: none run, each named in a
/// warning (decision 22); yes on the terminal runs them; no migrations,
/// no question.
#[tokio::test]
async fn migrations_skipped_are_named_and_the_question_decides() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    // A warning notice in the tree, under the step that found them (ops
    // decision 39).
    in_order(
        &ran.screen,
        &[
            "Checked for new announcements",
            "! Skipped migrations: Sandbox migrate-b, Saltbox migrate-a",
            "Saltbox configuration validated",
        ],
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());

    let flags = args(&["--skip-self-update"]);
    let (world, _, _) = migrations_world();
    let ran = world
        .run_migrating(&flags, Ok(()), &[], None, &roomy(), Some(false))
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(ran.confirmed, [update::MIGRATIONS_QUESTION]);
    assert!(
        ran.screen.contains("! Skipped migrations:"),
        "{}",
        ran.screen
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());

    let (world, _, _) = migrations_world();
    let ran = world
        .run_migrating(&flags, Ok(()), &[], None, &roomy(), Some(true))
        .await;
    assert_eq!(ran.error, None, "{}{}", ran.screen, ran.lines);
    assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
    assert!(
        ran.screen
            .contains("› Migrations run: Sandbox migrate-b, Saltbox migrate-a"),
        "{}",
        ran.screen
    );

    // No migration among the new announcements: nothing asked.
    let world = World::new("master", "master");
    let ran = world
        .run_migrating(&flags, Ok(()), &[], None, &roomy(), None)
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(ran.confirmed.is_empty(), "{:?}", ran.confirmed);
}

/// sb interrupted before a migration's playbook starts (here a SIGTERM as
/// the question is answered): exec's attached run doesn't start it and
/// is interrupted, and the warning names it and the one after it, each
/// with its by-hand line, before the run ends (ops difference 43).
#[tokio::test]
async fn an_interrupt_names_what_is_left_in_a_warning() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    world.interrupt_at_confirm.set(true);
    let flags = args(&["--reset-branch", "--skip-self-update"]);
    let ran = world
        .run_migrating(&flags, Ok(()), &[], None, &roomy(), Some(true))
        .await;
    assert!(ran.error.is_some(), "{}", ran.lines);
    assert!(
        ran.lines.contains(
            "Migrations interrupted; to run by hand: sb install sandbox-migrate-b, sb install \
             migrate-a"
        ),
        "{}",
        ran.lines
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
    assert!(
        !ran.lines.contains("All migrations completed"),
        "{}",
        ran.lines
    );
}

/// The migrations question itself interrupted (Ctrl-C, a hangup, a
/// SIGTERM while it waits): nothing runs, the run ends with the
/// question's own error, and a warning notice in the tree names every
/// migration it offered, in order, as the lines that run them by hand,
/// or the next update, which offers them again (difference 43, decision
/// 54).
#[tokio::test]
async fn an_interrupted_migrations_question_names_every_migration() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    world.interrupt_at_confirm.set(true);
    let flags = args(&["--reset-branch", "--skip-self-update"]);
    let ran = world
        .run_migrating(&flags, Ok(()), &[], None, &roomy(), None)
        .await;
    assert_eq!(ran.confirmed, [update::MIGRATIONS_QUESTION]);
    assert_eq!(ran.error.as_deref(), Some("interrupted"), "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "Checked for new announcements",
            "! Migrations interrupted; to run by hand: sb install sandbox-migrate-b, sb install \
             migrate-a",
            "which offers them",
        ],
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
    assert!(
        !ran.screen.contains("Validating Saltbox configuration"),
        "{}",
        ran.screen
    );
    assert!(!ran.lines.contains(NOT_COMPARED), "{}", ran.lines);
}

/// Ctrl-C during a migration reaches Ansible, which exits 99
/// (`KEYBOARD_INTERRUPT`): the failure's text names the interrupted
/// migration and the one after it, nothing else runs.
#[tokio::test]
async fn ansibles_own_ctrl_c_exit_names_what_is_left() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let _ = world.host.stand_in(
        "ansible-playbook",
        &format!(
            "case \"$*\" in\n*--list-tags*) cat <<'LIST'\n{}LIST\n;;\n*) exit 99 ;;\nesac",
            sb_ops::testing::LIST_TAGS
        ),
    );
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "run",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    let error = ran.error.expect("an interrupted migration");
    assert!(
        error.starts_with(
            "failed to execute migration 'migrate-b' for Sandbox repository (to run by hand: \
             sb install sandbox-migrate-b, sb install migrate-a): "
        ),
        "{error}"
    );
    assert!(error.contains("exited with code 99"), "{error}");
    assert_eq!(tag_runs(&world).len(), 1, "{:?}", world.host.calls());
    assert!(
        !ran.screen.contains("Validating Saltbox configuration"),
        "{}",
        ran.screen
    );
}

/// A failing migration stops the run with the spec's text (exit 1): the
/// later migration and validation don't run.
#[tokio::test]
async fn a_failing_migration_stops_with_its_words() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, fail) = migrations_world();
    std::fs::write(&fail, "").expect("fail marker");
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "run",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    let error = ran.error.expect("a failed migration");
    assert!(
        // The failed one and the one after it, each with the line that
        // runs it by hand (the maintainer, 2026-11-17: ops difference 43).
        error.starts_with(
            "failed to execute migration 'migrate-b' for Sandbox repository (to run by hand: \
             sb install sandbox-migrate-b, sb install migrate-a): "
        ),
        "{error}"
    );
    assert!(error.contains("exited with code 2"), "{error}");
    // The playbook ran: its output above says why, so the block has no log
    // pointer (the maintainer, 2026-11-18).
    let block = ran.block.expect("a block");
    assert!(block.contains("exited with code 2"), "{block}");
    assert!(!block.contains("POINTER"), "{block}");
    assert_eq!(tag_runs(&world).len(), 1, "{:?}", world.host.calls());
    assert!(
        !ran.lines.contains("All migrations completed"),
        "{}",
        ran.lines
    );
    assert!(
        !ran.screen.contains("Validating Saltbox configuration"),
        "{}",
        ran.screen
    );
    // The announcements were compared before it: no pointer to them.
    assert!(!ran.lines.contains(NOT_COMPARED), "{}", ran.lines);
}

/// Saltbox's closing hint (ops spec, "What moved, and the closing hint":
/// hint H2), as the block's plain text.
const SALTBOX_HINT: &str = "\
Saltbox's files are updated; your server and apps are not yet. To apply it:
  sb install saltbox       your main tag (or mediabox, feederbox, core)
  sb install core,<apps>   the minimum: core plus the apps you run
";

/// Sandbox's closing hint, when only Sandbox moved.
const SANDBOX_HINT: &str = "\
Sandbox's files are updated; your Sandbox apps are not yet. To apply it:
  sb install sandbox-<app>   each Sandbox app you run
  sb install sandbox-roles   the apps you list in sandbox_roles
";

/// The tags the stand-in lists in a checkout without `tags.txt`
/// (sb-ops' `LIST_TAGS`).
const DEFAULT_TAGS: &str = "always, authelia, docker, plex, sanity-check, sonarr, traefik";

/// A checkout's HEAD as the block shows it: its first 7 characters.
fn short(path: &Path) -> String {
    sb_ops::testing::git(path, &["rev-parse", "HEAD"])[..7].to_owned()
}

/// `remote`'s master gets `tags.txt` holding `tags` (`a, b`), so the next
/// pull moves the checkout and its listing gives those tags.
fn retag(remote: &sb_ops::testing::Remote, tags: &str) {
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit("tags.txt", tags);
}

/// What moved (ops spec, "What moved, and the closing hint"; decisions 36
/// and 37), on `lines` after the last tree: a first update with nothing
/// to pull, both up to date and no hint; Sandbox's pull adding two tags
/// and removing one, its range, the tags with `sandbox-`, and Sandbox's
/// hint; Saltbox's pull with the same tags, `, no tag changes` and H2;
/// both moving, Saltbox's tags as typed and H2 alone.
#[tokio::test]
async fn what_moved_shows_each_range_the_tags_a_pull_changed_and_the_hint() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let (flags, disk) = (args(&PIPED), roomy());
    let run = || world.run(&flags, Err("piped".to_owned()), &[], None, &disk);
    let ran = run().await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  already up to date ({saltbox})\nSandbox  already up to date ({sandbox})\n"
        )
    );

    retag(
        &world.sb.sandbox_remote,
        "always, authelia, docker, karakeep, plex, sanity-check, sonarr, tracearr",
    );
    let ran = run().await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let moved = short(&world.sandbox());
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  already up to date ({saltbox})\nSandbox  {sandbox} → {moved}\n  \
             New tags:      sandbox-karakeep, sandbox-tracearr\n  \
             Removed tags:  sandbox-traefik\n\n{SANDBOX_HINT}"
        )
    );
    let sandbox = moved;

    retag(&world.sb.saltbox_remote, DEFAULT_TAGS);
    let ran = run().await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let moved = short(&world.saltbox());
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {moved}, no tag changes\n\
             Sandbox  already up to date ({sandbox})\n\n{SALTBOX_HINT}"
        )
    );
    let saltbox = moved;

    retag(
        &world.sb.saltbox_remote,
        "always, docker, plex, sanity-check, sonarr, traefik",
    );
    retag(&world.sb.sandbox_remote, "always, karakeep");
    let ran = run().await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let (saltbox_now, sandbox_now) = (short(&world.saltbox()), short(&world.sandbox()));
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {saltbox_now}\n  Removed tags:  authelia\n\
             Sandbox  {sandbox} → {sandbox_now}\n  Removed tags:  sandbox-authelia, \
             sandbox-docker, sandbox-plex,\n                 sandbox-sanity-check, \
             sandbox-sonarr, sandbox-tracearr\n\n{SALTBOX_HINT}"
        )
    );
}

/// The first update on a host with no cache (decision 37): the pull's
/// range, never every tag as new.
#[tokio::test]
async fn the_first_update_on_a_host_with_no_cache_shows_only_the_range() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    assert!(!world.saltbox().join("cache.json").exists());
    let saltbox = short(&world.saltbox());
    retag(&world.sb.saltbox_remote, "plex, sonarr");
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\nSandbox  already up to date ({})\n\n{SALTBOX_HINT}",
            short(&world.saltbox()),
            short(&world.sandbox())
        )
    );
}

/// The tags show only when the old entry was valid for the commit before
/// the pull (decision 37): a valid entry written by hand, as sb-go writes
/// one, shows them; each other case shows the range only: no file, no
/// entry, an unreadable file (over cli-core's 1 MiB), a corrupt file, an
/// entry of another shape, an entry for another commit, empty tags.
#[tokio::test]
async fn the_tags_show_only_from_an_old_entry_valid_for_the_commit_before_the_pull() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let file = world.saltbox().join("cache.json");
    let key = serde_json::to_string(&world.saltbox().display().to_string()).expect("key");
    let entry = |value: &str| format!("{{{key}:{value}}}");
    let cases = [
        "a valid entry",
        "no file",
        "no entry",
        "an unreadable file",
        "a corrupt file",
        "another shape",
        "another commit",
        "empty tags",
    ];
    for (at, case) in cases.into_iter().enumerate() {
        let old = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
        // The file's text, or none.
        let text = match case {
            "a valid entry" => Some(entry(&format!(r#"{{"commit":"{old}","tags":["plex"]}}"#))),
            "no file" => None,
            "no entry" => Some("{}".to_owned()),
            "an unreadable file" => Some(" ".repeat(1024 * 1024 + 1)),
            "a corrupt file" => Some("{not json".to_owned()),
            "another shape" => Some(entry(&format!(r#"{{"commit":"{old}","tags":"plex"}}"#))),
            "another commit" => Some(entry(&format!(
                r#"{{"commit":"{}","tags":["plex"]}}"#,
                "0".repeat(40)
            ))),
            "empty tags" => Some(entry(&format!(r#"{{"commit":"{old}","tags":[]}}"#))),
            _ => unreachable!("{case}"),
        };
        match text {
            Some(text) => std::fs::write(&file, text).expect("cache"),
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
        retag(&world.sb.saltbox_remote, &format!("plex, case-{at}"));
        let ran = world
            .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(ran.error, None, "{case}: {}", ran.screen);
        let range = format!("Saltbox  {} → {}\n", &old[..7], short(&world.saltbox()));
        if case == "a valid entry" {
            assert!(
                ran.lines
                    .contains(&format!("\n{range}  New tags:      case-{at}\n")),
                "{case}: {}",
                ran.lines
            );
            assert!(
                !ran.lines.contains("Removed tags:"),
                "{case}: {}",
                ran.lines
            );
        } else {
            assert!(
                ran.lines.contains(&format!("\n{range}Sandbox  ")),
                "{case}: {}",
                ran.lines
            );
            assert!(!ran.lines.contains("tags:"), "{case}: {}", ran.lines);
        }
        assert!(ran.lines.ends_with(SALTBOX_HINT), "{case}: {}", ran.lines);
    }
}

/// A rebuild that fails after the pull (decisions 37 and 38): the run's
/// error, the range only, no hint. Since decision 46 the rebuilds come
/// after Sandbox's step, so Sandbox is pulled and named too.
#[tokio::test]
async fn a_failed_rebuild_shows_the_range_only_and_no_hint() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let saltbox = short(&world.saltbox());
    retag(&world.sb.saltbox_remote, "plex, sonarr");
    world.host.fail("ansible-playbook");
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "├── ✓ Saltbox and Sandbox updated",
            "── ✗ Updating Saltbox tags cache",
        ],
    );
    // Sandbox didn't move and its entry is valid: no rebuild is due.
    assert!(
        !ran.screen.contains("Updating Sandbox tags cache"),
        "{}",
        ran.screen
    );
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\nSandbox  already up to date ({})\n",
            short(&world.saltbox()),
            short(&world.sandbox())
        )
    );
}

/// Saltbox's runtime failing after its pull (decision 38): the pull is
/// named (its HEAD is read before the runtime), the range only, no hint.
/// Since decision 46 the runtime comes after both git phases, so
/// Sandbox's pull is named too.
#[tokio::test]
async fn a_runtime_failure_after_the_pull_still_names_it() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let saltbox = short(&world.saltbox());
    // The pull brings a new lock, so the venv is rebuilt, and its sync
    // fails (python-env's stand-in uv).
    retag(&world.sb.saltbox_remote, "plex, sonarr");
    let layout = &world.sb.tree.layout;
    let lock = layout
        .lock
        .strip_prefix(&layout.checkout)
        .expect("in the checkout");
    world.sb.saltbox_remote.commit(
        &lock.display().to_string(),
        "ansible==12.1.0 --hash=sha256:01\n",
    );
    world.sb.tree.fail("pip-sync");
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        !ran.screen.contains("Updating Saltbox tags cache"),
        "{}",
        ran.screen
    );
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\nSandbox  already up to date ({})\n",
            short(&world.saltbox()),
            short(&world.sandbox())
        )
    );
}

/// A failure after Saltbox's pull (decision 38): the Saltbox checkout
/// that moved is named, the Sandbox step that failed isn't, no hint.
#[tokio::test]
async fn a_failure_after_saltboxs_pull_shows_what_moved_without_the_hint() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let saltbox = short(&world.saltbox());
    retag(&world.sb.saltbox_remote, DEFAULT_TAGS);
    std::fs::remove_dir_all(world.sandbox()).expect("remove sandbox");
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.screen.contains("error updating Sandbox"),
        "{}",
        ran.screen
    );
    // No listing after a failed git phase (decision 46): Saltbox's range
    // only.
    assert!(!ran.screen.contains("tags cache"), "{}", ran.screen);
    assert_eq!(
        ran.lines,
        format!("\nSaltbox  {saltbox} → {}\n", short(&world.saltbox()))
    );
}

/// The pointer under a moved checkout's range when the run ended before
/// its announcements were compared (ops spec, "What moved, and the
/// closing hint").
const NOT_COMPARED: &str = "Announcements not compared";

/// `checkout`'s pointer line for the commit `old` (its 7 characters).
fn not_compared(repo: &str, old: &str) -> String {
    format!(
        "  Announcements not compared; to see them:\n    sb announcements preview --repo \
         {repo} --since {old}\n"
    )
}

/// Both checkouts move with a new announcement asking for a migration,
/// and the run fails at the tag listing, before the announcements are
/// compared: under each range the line that shows them, with that
/// checkout's own repository and old commit, and no hint; no migration
/// runs.
#[tokio::test]
async fn a_failure_before_the_comparison_points_to_each_checkouts_announcements() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
    world.host.fail("ansible-playbook");
    let flags = args(&[
        "--reset-branch",
        "--migrations",
        "run",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.screen.contains("✗ Updating Saltbox tags cache"),
        "{}",
        ran.screen
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\n{}Sandbox  {sandbox} → {}\n{}",
            short(&world.saltbox()),
            not_compared("saltbox", &saltbox),
            short(&world.sandbox()),
            not_compared("sandbox", &sandbox),
        )
    );
}

/// Only the checkout whose announcements file changed gets the line:
/// Saltbox, which has a file already, moves with new tags only, Sandbox
/// with its first announcement, and the Saltbox listing fails.
#[tokio::test]
async fn the_pointer_shows_only_where_the_announcements_changed() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit(
        "announcements.yml",
        "announcements:\n- date: '2026-10-01'\n  title: Older\n  message: Read it\n",
    );
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
    retag(&world.sb.saltbox_remote, "plex, sonarr");
    let remote = &world.sb.sandbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit(
        "announcements.yml",
        "announcements:\n- date: '2026-11-01'\n  title: Invented\n  message: Read it\n",
    );
    world.host.fail("ansible-playbook");
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\nSandbox  {sandbox} → {}\n{}",
            short(&world.saltbox()),
            short(&world.sandbox()),
            not_compared("sandbox", &sandbox),
        )
    );
}

/// An announcements file that couldn't be read before the pull may hide
/// new entries: a run that ends before the comparison points to them.
#[tokio::test]
async fn a_file_unreadable_before_the_pull_still_gets_the_pointer() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let flags = args(&PIPED);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let saltbox = short(&world.saltbox());
    // Invented and not YAML; the update discards it with the other local
    // changes, and the pull brings the remote's file.
    std::fs::write(world.saltbox().join("announcements.yml"), "{not yaml").expect("broken");
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit(
        "announcements.yml",
        "announcements:\n- date: '2026-11-01'\n  title: Invented\n  message: Read it\n",
    );
    world.host.fail("ansible-playbook");
    let discard = args(&[&PIPED[..], &["--discard-local"]].concat());
    let ran = world
        .run(&discard, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.lines.contains(&format!(
            "\nSaltbox  {saltbox} → {}\n{}",
            short(&world.saltbox()),
            not_compared("saltbox", &saltbox)
        )),
        "{}",
        ran.lines
    );
}

/// Sandbox's step fails after Saltbox's pull brought a new announcement:
/// Saltbox's range and its line, nothing of Sandbox's.
#[tokio::test]
async fn a_failure_after_saltboxs_pull_points_to_its_announcements() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let saltbox = short(&world.saltbox());
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit(
        "announcements.yml",
        "announcements:\n- date: '2026-11-01'\n  title: Invented\n  message: Read it\n",
    );
    std::fs::remove_dir_all(world.sandbox()).expect("remove sandbox");
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox} → {}\n{}",
            short(&world.saltbox()),
            not_compared("saltbox", &saltbox),
        )
    );
}

/// `remote`'s master gets a submodule whose repository isn't there
/// (invented), so a pull resets the checkout to that commit and then
/// fails at its submodule update.
fn broken_submodule(world: &World, remote: &sb_ops::testing::Remote) {
    let work = remote.work();
    let git = |args: &[&str]| sb_ops::testing::git(&work, args);
    let _ = git(&["checkout", "--quiet", "master"]);
    let revision = git(&["rev-parse", "HEAD"]);
    let missing = world.sb.tree.root.path().join("unavailable.git");
    std::fs::write(
        work.join(".gitmodules"),
        format!(
            "[submodule \"broken\"]\n\tpath = broken\n\turl = file://{}\n",
            missing.display()
        ),
    )
    .expect(".gitmodules");
    let _ = git(&["add", ".gitmodules"]);
    let _ = git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{revision},broken"),
    ]);
    let _ = git(&["commit", "--quiet", "-m", "add a submodule"]);
    let _ = git(&["push", "--quiet", "origin", "HEAD"]);
}

/// The flags of a run that would run the migrations it finds.
const MIGRATING: [&str; 4] = [
    "--reset-branch",
    "--migrations",
    "run",
    "--skip-self-update",
];

/// Saltbox's pull resets it to a commit with a new announcement asking
/// for a migration, then fails at the submodule update (ops spec, "What
/// moved, and the closing hint"): its range and its pointer all the
/// same, the error kept, no migration run. In turn Sandbox's git phase
/// never starts; at once Sandbox's pull finishes and gets its own.
#[tokio::test]
async fn a_failure_after_saltboxs_reset_still_points_to_its_announcements() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let (world, _, _) = migrations_world();
        world.cores.set(Some(cores));
        let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
        broken_submodule(&world, &world.sb.saltbox_remote);
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert!(
            ran.screen.contains("✗ Updating git submodules"),
            "{cores}: {}",
            ran.screen
        );
        assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
        assert!(world.saltbox().join("announcements.yml").is_file());
        let saltboxs = format!(
            "\nSaltbox  {saltbox} → {}\n{}",
            short(&world.saltbox()),
            not_compared("saltbox", &saltbox),
        );
        let expected = if cores == 2 {
            format!(
                "{saltboxs}Sandbox  {sandbox} → {}\n{}",
                short(&world.sandbox()),
                not_compared("sandbox", &sandbox),
            )
        } else {
            assert_eq!(short(&world.sandbox()), sandbox);
            saltboxs
        };
        assert_eq!(ran.lines, expected, "{cores}: {}", ran.screen);
    }
}

/// The same failure in Sandbox's git phase, in turn and at once:
/// Saltbox's finished pull and Sandbox's reset both get their range and
/// pointer.
#[tokio::test]
async fn a_failure_after_sandboxs_reset_still_points_to_its_announcements() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let (world, _, _) = migrations_world();
        world.cores.set(Some(cores));
        let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
        broken_submodule(&world, &world.sb.sandbox_remote);
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert!(
            ran.screen.contains("✗ Updating git submodules"),
            "{cores}: {}",
            ran.screen
        );
        assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
        assert_eq!(
            ran.lines,
            format!(
                "\nSaltbox  {saltbox} → {}\n{}Sandbox  {sandbox} → {}\n{}",
                short(&world.saltbox()),
                not_compared("saltbox", &saltbox),
                short(&world.sandbox()),
                not_compared("sandbox", &sandbox),
            ),
            "{cores}: {}",
            ran.screen
        );
    }
}

/// Saltbox's fetch fails before anything in it changed: no line for it,
/// in turn or at once; at once Sandbox's finished pull keeps its own.
#[tokio::test]
async fn a_git_phase_that_fails_before_any_change_gets_no_line() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let (world, _, _) = migrations_world();
        world.cores.set(Some(cores));
        let (saltbox, sandbox) = (short(&world.saltbox()), short(&world.sandbox()));
        let missing = world.sb.tree.root.path().join("unavailable.git");
        let url = format!("file://{}", missing.display());
        let _ = sb_ops::testing::git(&world.saltbox(), &["remote", "set-url", "origin", &url]);
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert_eq!(short(&world.saltbox()), saltbox);
        let expected = if cores == 2 {
            format!(
                "\nSandbox  {sandbox} → {}\n{}",
                short(&world.sandbox()),
                not_compared("sandbox", &sandbox),
            )
        } else {
            String::new()
        };
        assert_eq!(ran.lines, expected, "{cores}: {}", ran.screen);
    }
}

/// `checkout`'s comparison record in the world's sb state directory
/// (ops spec, decision 54).
fn record(world: &World, repo: &str) -> PathBuf {
    world
        .sb
        .tree
        .layout
        .state
        .join(format!("announcements-since-{repo}"))
}

/// What `checkout`'s record holds, `None` when there is none.
fn recorded(world: &World, repo: &str) -> Option<String> {
    std::fs::read_to_string(record(world, repo))
        .ok()
        .map(|text| text.trim_end().to_owned())
}

/// A run that fails at the tag listing after both pulls brought a
/// migration keeps each checkout's commit before its pull; the retry
/// offers both migrations and runs them, clearing the records; a third
/// run offers nothing again.
#[tokio::test]
async fn a_failed_run_offers_its_migrations_on_the_retry_once() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let olds = [
        sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]),
        sb_ops::testing::git(&world.sandbox(), &["rev-parse", "HEAD"]),
    ];
    let flags = args(&MIGRATING);
    world.host.fail("ansible-playbook");
    let first = world
        .run(&flags, Err("no terminal".into()), &[], None, &roomy())
        .await;
    assert!(
        first.error.is_some() && first.screen.contains("tags cache"),
        "{}",
        first.screen
    );
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
    assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&olds[0]));
    assert_eq!(recorded(&world, "sandbox").as_ref(), Some(&olds[1]));
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let retry = world
        .run(&flags, Err("no terminal".into()), &[], None, &roomy())
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    assert_eq!(tag_runs(&world).len(), 2, "{}", retry.lines);
    let short = &olds[0][..7];
    assert!(
        retry.screen.contains(&format!(
            "Saltbox: announcements compared since {short}, which has no announcements.yml: \
             every announcement is new"
        )),
        "{}",
        retry.screen
    );
    assert_eq!(recorded(&world, "saltbox"), None);
    assert_eq!(recorded(&world, "sandbox"), None);
    let third = world
        .run(&flags, Err("no terminal".into()), &[], None, &roomy())
        .await;
    assert_eq!(third.error, None, "{}", third.screen);
    assert_eq!(tag_runs(&world).len(), 2, "{}", third.lines);
}

/// The recorded commit has an announcements file: the retry compares
/// with it, so only the entry the failed run's pull brought is new, and
/// its migration alone runs.
#[tokio::test]
async fn a_retry_compares_from_the_recorded_commits_file() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let older = "announcements:\n- date: '2026-10-01'\n  title: Older\n  message: Seen\n";
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit("announcements.yml", older);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let old = short(&world.saltbox());
    remote.commit(
        "announcements.yml",
        &format!(
            "{older}- date: '2026-11-02'\n  title: Moved\n  message: Run it\n  migration:\n    \
             required: true\n    tag: migrate-a\n"
        ),
    );
    world.host.fail("ansible-playbook");
    let flags = args(&MIGRATING);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let retry = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    assert!(
        retry.screen.contains(&format!(
            "› Saltbox: announcements compared since {old}, where an earlier update ended \
             before comparing them"
        )),
        "{}",
        retry.screen
    );
    let runs = tag_runs(&world);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains("migrate-a"), "{runs:?}");
    assert!(!retry.screen.contains("Older"), "{}", retry.screen);
}

/// Saltbox fails at its submodule update after its reset brought a
/// migration, in turn and at once; upstream then drops the submodule and
/// the retry runs Saltbox's migration (and, at once, Sandbox's, whose
/// pull had finished).
#[tokio::test]
async fn a_retry_after_a_failure_after_the_reset_runs_its_migration() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let (world, _, _) = migrations_world();
        world.cores.set(Some(cores));
        broken_submodule(&world, &world.sb.saltbox_remote);
        let flags = args(&MIGRATING);
        let ran = world
            .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert!(
            ran.lines.contains("preview --repo saltbox"),
            "{}",
            ran.lines
        );
        let work = world.sb.saltbox_remote.work();
        let _ = sb_ops::testing::git(&work, &["revert", "--no-edit", "HEAD"]);
        let _ = sb_ops::testing::git(&work, &["push", "--quiet", "origin", "HEAD"]);
        let retry = world
            .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(retry.error, None, "{cores}: {}", retry.screen);
        let runs = tag_runs(&world);
        assert_eq!(
            runs.iter().filter(|run| run.contains("migrate-a")).count(),
            1,
            "{cores}: {runs:?}"
        );
        assert_eq!(
            runs.iter().filter(|run| run.contains("migrate-b")).count(),
            1,
            "{cores}: {runs:?}"
        );
    }
}

/// The question answered no (`--migrations skip`) clears the records as
/// a run does: the migrations aren't offered again.
#[tokio::test]
async fn a_skipped_question_clears_the_records() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    world.host.fail("ansible-playbook");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(recorded(&world, "saltbox").is_some());
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let skip = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(skip.error, None, "{}", skip.screen);
    assert!(
        skip.screen
            .contains("Skipped migrations: Sandbox migrate-b, Saltbox migrate-a"),
        "{}",
        skip.screen
    );
    assert_eq!(recorded(&world, "saltbox"), None);
    assert_eq!(recorded(&world, "sandbox"), None);
    let again = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(again.error, None, "{}", again.screen);
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
}

/// The migrations question interrupted keeps the records: the next run
/// offers the same migrations, and runs them.
#[tokio::test]
async fn an_interrupted_question_keeps_the_records() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let old = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    world.interrupt_at_confirm.set(true);
    let asked = args(&["--reset-branch", "--skip-self-update"]);
    let ran = world
        .run_migrating(&asked, Ok(()), &[], None, &roomy(), None)
        .await;
    assert!(
        ran.error.is_some() && !ran.confirmed.is_empty(),
        "{}",
        ran.screen
    );
    assert_eq!(recorded(&world, "saltbox"), Some(old));
    assert!(recorded(&world, "sandbox").is_some());
    world.interrupt_at_confirm.set(false);
    let retry = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
    assert_eq!(recorded(&world, "saltbox"), None);
}

/// Two failed runs in a row, the second after another upstream commit:
/// the record keeps the first run's commit, the second run's pointer
/// names it (what the retry compares from), and the retry offers the
/// migration the first pull brought.
#[tokio::test]
async fn two_failures_in_a_row_keep_the_oldest_commit() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let old = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    world.host.fail("ansible-playbook");
    let flags = args(&MIGRATING);
    let first = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(first.error.is_some(), "{}", first.screen);
    let first_new = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    retag(&world.sb.saltbox_remote, DEFAULT_TAGS);
    let second = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(second.error.is_some(), "{}", second.screen);
    assert!(
        second.lines.contains(&format!(
            "\nSaltbox  {} → {}\n{}",
            &first_new[..7],
            short(&world.saltbox()),
            not_compared("saltbox", &old[..7])
        )),
        "{}",
        second.lines
    );
    assert_eq!(recorded(&world, "saltbox"), Some(old));
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let retry = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
}

/// A recorded commit the checkout doesn't have (an upstream history
/// rewrite) isn't taken as no announcements, which would offer every old
/// migration again: a warning names the record and the commit, and the
/// update compares with the file before its pull, so only the new
/// entry's migration runs.
#[tokio::test]
async fn a_recorded_commit_the_checkout_lacks_falls_back_to_the_file_before_the_pull() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let migration = |date: &str, tag: &str| {
        format!(
            "- date: '{date}'\n  title: Moved\n  message: Run it\n  migration:\n    \
             required: true\n    tag: {tag}\n"
        )
    };
    let older = format!("announcements:\n{}", migration("2026-10-01", "migrate-old"));
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit("announcements.yml", &older);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    remote.commit(
        "announcements.yml",
        &format!("{older}{}", migration("2026-11-02", "migrate-a")),
    );
    // An invented commit id the checkout doesn't have.
    let missing = "3".repeat(40);
    let file = record(&world, "saltbox");
    std::fs::create_dir_all(file.parent().expect("state")).expect("state");
    std::fs::write(&file, format!("{missing}\n")).expect("record");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen.contains(&format!(
            "! Saltbox: comparison record {} not used ({} isn't a commit in the checkout)",
            file.display(),
            &missing[..7]
        )),
        "{}",
        ran.screen
    );
    let runs = tag_runs(&world);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains("migrate-a"), "{runs:?}");
    assert_eq!(recorded(&world, "saltbox"), None);
}

/// A record whose commit the checkout lacks is voided: the tag listing
/// failing, the record then holds this run's HEAD before its pull and
/// the pointer names that commit; the retry runs Saltbox's migration
/// once.
#[tokio::test]
async fn a_recorded_commit_the_checkout_lacks_is_replaced_by_the_pre_pull_head() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let old = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    let file = record(&world, "saltbox");
    std::fs::create_dir_all(file.parent().expect("state")).expect("state");
    // An invented commit id the checkout doesn't have.
    std::fs::write(&file, format!("{}\n", "3".repeat(40))).expect("record");
    world.host.fail("ansible-playbook");
    let flags = args(&MIGRATING);
    let ran = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.screen
            .contains("3333333 isn't a commit in the checkout"),
        "{}",
        ran.screen
    );
    assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&old));
    assert!(
        ran.lines.contains(&not_compared("saltbox", &old[..7])),
        "{}",
        ran.lines
    );
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let retry = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    let runs = tag_runs(&world);
    assert_eq!(
        runs.iter().filter(|run| run.contains("migrate-a")).count(),
        1,
        "{runs:?}"
    );
}

/// A record on history unrelated to the checkout's HEAD (a commit object
/// the checkout has but its branch never had) is voided as one the
/// checkout lacks.
#[tokio::test]
async fn a_record_off_the_pre_pull_history_is_replaced() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let saltbox = world.saltbox();
    let old = sb_ops::testing::git(&saltbox, &["rev-parse", "HEAD"]);
    let tree = sb_ops::testing::git(&saltbox, &["rev-parse", "HEAD^{tree}"]);
    let unrelated = sb_ops::testing::git(&saltbox, &["commit-tree", &tree, "-m", "unrelated"]);
    let file = record(&world, "saltbox");
    std::fs::create_dir_all(file.parent().expect("state")).expect("state");
    std::fs::write(&file, format!("{unrelated}\n")).expect("record");
    world.host.fail("ansible-playbook");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(
        ran.screen.contains(&format!(
            "{} isn't in the history of {}",
            &unrelated[..7],
            &old[..7]
        )),
        "{}",
        ran.screen
    );
    assert_eq!(recorded(&world, "saltbox"), Some(old));
}

/// A commit object in `checkout` whose history git can't read: HEAD's
/// tree, an invented parent whose loose object is corrupt. `file_at`
/// reads it, `merge-base --is-ancestor` fails on it (git's error, not
/// "off the history"); fetches never reach it, no ref naming it. Its id.
fn unreadable_history(checkout: &Path) -> String {
    let git_dir = checkout.join(".git");
    // An invented object id, its loose object garbage.
    let parent = "4".repeat(40);
    let objects = git_dir.join("objects").join(&parent[..2]);
    std::fs::create_dir_all(&objects).expect("objects");
    std::fs::write(objects.join(&parent[2..]), "garbage\n").expect("corrupt object");
    let tree = sb_ops::testing::git(checkout, &["rev-parse", "HEAD^{tree}"]);
    let body = git_dir.join("invented-commit");
    std::fs::write(
        &body,
        format!(
            "tree {tree}\nparent {parent}\nauthor sb <sb> 1700000000 +0000\ncommitter sb <sb> \
             1700000000 +0000\n\ninvented\n"
        ),
    )
    .expect("commit body");
    let body = body.to_str().expect("a UTF-8 path");
    sb_ops::testing::git(
        checkout,
        &["hash-object", "-t", "commit", "-w", "--literally", body],
    )
}

/// A record git can't check (its ancestor check git's own error, a
/// corrupt object, not a stopped read) is voided (decision 54): the
/// update compares with the file before its pull, with a warning; the
/// question answered, the record is gone, and a run that fails before
/// the comparison has this run's HEAD before its pull written over it,
/// and names that commit in the pointer.
#[tokio::test]
async fn a_record_git_cant_check_is_voided() {
    let _spawns = SPAWNS.lock().await;
    for fails in [false, true] {
        let (world, _, _) = migrations_world();
        let old = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
        let unusable = unreadable_history(&world.saltbox());
        let file = record(&world, "saltbox");
        std::fs::create_dir_all(file.parent().expect("state")).expect("state");
        std::fs::write(&file, format!("{unusable}\n")).expect("record");
        if fails {
            world.host.fail("ansible-playbook");
        }
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(
            ran.screen.contains(&format!(
                "! Saltbox: comparison record {} not used (",
                file.display()
            )) && ran
                .screen
                .contains("and this run's commit recorded in its place"),
            "{fails}: {}",
            ran.screen
        );
        if fails {
            assert!(ran.error.is_some(), "{}", ran.screen);
            assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&old));
            assert!(
                ran.lines.contains(&not_compared("saltbox", &old[..7])),
                "{}",
                ran.lines
            );
        } else {
            assert_eq!(ran.error, None, "{}", ran.screen);
            assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
            assert_eq!(recorded(&world, "saltbox"), None);
            assert_eq!(recorded(&world, "sandbox"), None);
        }
    }
}

/// Saltbox's checkout a shallow clone (`git clone --depth 1`, as setup
/// makes it), its HEAD the shallow root: a run that fails at the tag
/// listing records that commit; the retry compares from it (in the
/// checkout and in its HEAD's history, though its parents aren't) and
/// runs its migration; a third run offers nothing.
#[tokio::test]
async fn a_record_at_a_shallow_clones_root_is_used() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let remote = &world.sb.saltbox_remote;
    let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
    remote.commit("notes.txt", "below it, the commit the clone cuts\n");
    let saltbox = world.saltbox();
    let shallow = world.sb.tree.root.path().join("shallow");
    let _ = sb_ops::testing::git(
        world.sb.tree.root.path(),
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            "-b",
            "master",
            &remote.url,
            shallow.to_str().expect("a UTF-8 path"),
        ],
    );
    std::fs::remove_dir_all(saltbox.join(".git")).expect("full clone's .git");
    std::fs::rename(shallow.join(".git"), saltbox.join(".git")).expect("shallow .git");
    let _ = sb_ops::testing::git(&saltbox, &["reset", "--quiet", "--hard"]);
    let old = sb_ops::testing::git(&saltbox, &["rev-parse", "HEAD"]);
    assert_eq!(
        std::fs::read_to_string(saltbox.join(".git/shallow")).expect("shallow"),
        format!("{old}\n")
    );
    remote.commit(
        "announcements.yml",
        "announcements:\n- date: '2026-11-02'\n  title: Moved\n  message: Run it\n  \
         migration:\n    required: true\n    tag: migrate-a\n",
    );
    world.host.fail("ansible-playbook");
    let flags = args(&MIGRATING);
    let first = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(first.error.is_some(), "{}", first.screen);
    assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&old));
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let migrate_a = |world: &World| {
        tag_runs(world)
            .iter()
            .filter(|run| run.contains("migrate-a"))
            .count()
    };
    let retry = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(retry.error, None, "{}", retry.screen);
    assert!(
        retry.screen.contains(&format!(
            "Saltbox: announcements compared since {}, which has no announcements.yml: every \
             announcement is new",
            &old[..7]
        )),
        "{}",
        retry.screen
    );
    assert_eq!(migrate_a(&world), 1, "{:?}", world.host.calls());
    assert_eq!(recorded(&world, "saltbox"), None);
    let third = world
        .run(&flags, Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(third.error, None, "{}", third.screen);
    assert_eq!(migrate_a(&world), 1, "{:?}", world.host.calls());
}

/// The migrations question answered no on a terminal clears the records,
/// as `--migrations skip` does.
#[tokio::test]
async fn an_interactive_no_clears_the_records() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    world.host.fail("ansible-playbook");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(recorded(&world, "saltbox").is_some());
    std::fs::remove_file(world.host.path("fail/ansible-playbook")).expect("unfail");
    let asked = args(&["--reset-branch", "--skip-self-update"]);
    let no = world
        .run_migrating(&asked, Ok(()), &[], None, &roomy(), Some(false))
        .await;
    assert_eq!(no.error, None, "{}", no.screen);
    assert_eq!(no.confirmed.len(), 1, "{:?}", no.confirmed);
    assert_eq!(recorded(&world, "saltbox"), None);
    assert_eq!(recorded(&world, "sandbox"), None);
    assert!(tag_runs(&world).is_empty(), "{:?}", world.host.calls());
}

/// A fetch that fails before anything changed leaves no record this run
/// wrote, in turn and at once; a record an earlier run left is kept.
#[tokio::test]
async fn a_failed_fetch_leaves_no_new_record() {
    let _spawns = SPAWNS.lock().await;
    for cores in [1, 2] {
        let (world, _, _) = migrations_world();
        world.cores.set(Some(cores));
        let saltbox = world.saltbox();
        let missing = world.sb.tree.root.path().join("unavailable.git");
        let url = format!("file://{}", missing.display());
        let _ = sb_ops::testing::git(&saltbox, &["remote", "set-url", "origin", &url]);
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert_eq!(recorded(&world, "saltbox"), None, "{cores}: {}", ran.screen);
        let head = sb_ops::testing::git(&saltbox, &["rev-parse", "HEAD"]);
        std::fs::write(record(&world, "saltbox"), format!("{head}\n")).expect("record");
        let ran = world
            .run(
                &args(&MIGRATING),
                Err("piped".to_owned()),
                &[],
                None,
                &roomy(),
            )
            .await;
        assert!(ran.error.is_some(), "{cores}: {}", ran.screen);
        assert_eq!(recorded(&world, "saltbox"), Some(head), "{cores}");
    }
}

/// A directory where a record goes: it can't be read, written or
/// removed, each a warning naming it, and the update completes.
#[tokio::test]
async fn a_record_that_cant_be_removed_warns_and_the_update_goes_on() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let file = record(&world, "saltbox");
    std::fs::create_dir_all(&file).expect("a directory in its place");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    for warning in ["not used", "not written", "not removed"] {
        assert!(
            ran.screen.contains(&format!(
                "! Saltbox: comparison record {} {warning}",
                file.display()
            )),
            "{warning}: {}",
            ran.screen
        );
    }
    assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
}

/// A record that isn't a commit id is a warning naming it; the update
/// compares with the file before the pull as without one, completes,
/// and leaves no record.
#[tokio::test]
async fn an_unreadable_record_warns_and_the_update_goes_on() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    let file = record(&world, "saltbox");
    std::fs::create_dir_all(file.parent().expect("state")).expect("state");
    std::fs::write(&file, "not a commit\n").expect("record");
    let ran = world
        .run(
            &args(&MIGRATING),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen.contains(&format!(
            "! Saltbox: comparison record {} not used (not a commit id)",
            file.display()
        )),
        "{}",
        ran.screen
    );
    assert_eq!(tag_runs(&world).len(), 2, "{:?}", world.host.calls());
    assert_eq!(recorded(&world, "saltbox"), None);
}

/// `--skip-git`, and a checkout left as it is (its local changes
/// question declined), neither write, use nor clear its record.
#[tokio::test]
async fn a_checkout_left_as_it_is_leaves_its_record_untouched() {
    let _spawns = SPAWNS.lock().await;
    let (world, _, _) = migrations_world();
    // Invented commit ids, which neither checkout has.
    let (saltbox, sandbox) = ("1".repeat(40), "2".repeat(40));
    std::fs::create_dir_all(world.sb.tree.layout.state.clone()).expect("state");
    std::fs::write(record(&world, "saltbox"), format!("{saltbox}\n")).expect("record");
    std::fs::write(record(&world, "sandbox"), format!("{sandbox}\n")).expect("record");
    let ran = world
        .run(
            &args(&["--skip-git", "--skip-self-update"]),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&saltbox));
    assert_eq!(recorded(&world, "sandbox").as_ref(), Some(&sandbox));
    std::fs::remove_file(record(&world, "sandbox")).expect("no sandbox record");
    dirty(&world.saltbox());
    // Saltbox's local changes question declined, Sandbox updated.
    let ran = world
        .run(&args(&MIGRATING), Ok(()), &[false], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(ran.lines.contains("Saltbox  left as is"), "{}", ran.lines);
    assert_eq!(recorded(&world, "saltbox").as_ref(), Some(&saltbox));
    assert_eq!(recorded(&world, "sandbox"), None);
    let runs = tag_runs(&world);
    assert!(
        runs.iter().all(|run| !run.contains("migrate-a")),
        "{runs:?}"
    );
}

/// The links sb-go's run of Saltbox's `bin/git/init-hooks` left in
/// `checkout`'s `.git/hooks`, each to `target`'s `bin/git/hooks-wrapper`
/// (invented: nothing there runs).
fn old_hook_links(checkout: &Path, target: &Path, names: &[&str]) {
    let hooks = checkout.join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("hooks");
    for name in names {
        std::os::unix::fs::symlink(target.join("bin/git/hooks-wrapper"), hooks.join(name))
            .expect("link");
    }
}

/// Whether `checkout`'s `.git/hooks` has an entry `name` (a dangling link
/// included).
fn has_hook(checkout: &Path, name: &str) -> bool {
    std::fs::symlink_metadata(checkout.join(".git/hooks").join(name)).is_ok()
}

/// update removes the old hooks script's links from the Saltbox checkout
/// after the git phases and puts a moved hook back, each change a notice
/// under the checkouts' step (ops decision 53); Sandbox's checkout is
/// never touched, even a link to Saltbox's wrapper; the next run has
/// nothing to clean and says nothing; under `--skip-git` it cleans too.
#[tokio::test]
async fn update_removes_the_old_hook_links_from_saltboxs_checkout() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let (saltbox, sandbox) = (world.saltbox(), world.sandbox());
    old_hook_links(&saltbox, &saltbox, &["post-merge", "pre-commit"]);
    std::fs::write(saltbox.join(".git/hooks/pre-commit.local"), "#!/bin/sh\n").expect("moved");
    old_hook_links(&sandbox, &sandbox, &["post-merge"]);
    old_hook_links(&sandbox, &saltbox, &["pre-commit"]);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "Saltbox and Sandbox updated",
            "› Saltbox: Removed old Git hook link .git/hooks/post-merge",
            "› Saltbox: Removed old Git hook link .git/hooks/pre-commit",
            "› Saltbox: Restored .git/hooks/pre-commit from pre-commit.local",
            "Saltbox configuration permissions secured",
        ],
    );
    assert!(!has_hook(&saltbox, "post-merge"));
    assert!(!has_hook(&saltbox, "pre-commit.local"));
    assert!(
        std::fs::symlink_metadata(saltbox.join(".git/hooks/pre-commit"))
            .expect("restored")
            .is_file()
    );
    assert!(has_hook(&sandbox, "post-merge") && has_hook(&sandbox, "pre-commit"));

    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(!ran.screen.contains("Git hook"), "{}", ran.screen);

    old_hook_links(&saltbox, &saltbox, &["pre-push"]);
    let ran = world
        .run(
            &args(&["--skip-git", "--skip-self-update"]),
            Err("piped".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(
        ran.screen
            .contains("› Saltbox: Removed old Git hook link .git/hooks/pre-push"),
        "{}",
        ran.screen
    );
    assert!(!has_hook(&saltbox, "pre-push"));
}

/// A path in a checkout and a file's bytes (none for a directory).
type Entry = (PathBuf, Option<Vec<u8>>);

/// [`snapshot`]'s: the entries, and git's state in one text.
type Snapshot = (Vec<Entry>, String);

/// A new commit on master in each remote, which an update would pull.
fn upstream(world: &World) {
    for remote in [&world.sb.saltbox_remote, &world.sb.sandbox_remote] {
        let _ = sb_ops::testing::git(&remote.work(), &["checkout", "--quiet", "master"]);
        remote.commit("upstream.txt", "new\n");
    }
}

/// sb's own files in the Saltbox checkout, which a run writes (ignored,
/// as Saltbox's .gitignore has them): the tags cache and the fact.
const OURS: [&str; 2] = ["cache.json", "ansible_facts.d"];

/// A checkout as it stands, byte for byte: every entry outside `.git`
/// with each file's bytes (std's `read_dir`, sorted), the index's and the
/// worktree's state (`git status`, ignored files too) and HEAD with the
/// local branches; sb's own files ([`OURS`]) aside.
fn snapshot(checkout: &Path) -> Snapshot {
    fn walk(dir: &Path, top: &Path, out: &mut Vec<Entry>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| entry.expect("entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path.strip_prefix(top).expect("inside").to_path_buf();
            if rel == Path::new(".git") || OURS.iter().any(|ours| rel.starts_with(ours)) {
                continue;
            }
            if path.is_dir() {
                out.push((rel, None));
                walk(&path, top, out);
            } else {
                out.push((rel, Some(std::fs::read(&path).expect("read"))));
            }
        }
    }
    let mut entries = Vec::new();
    walk(checkout, checkout, &mut entries);
    let git = |args: &[&str]| sb_ops::testing::git(checkout, args);
    let status: Vec<String> = git(&[
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignored",
    ])
    .lines()
    .filter(|line| {
        !OURS
            .iter()
            .any(|ours| line.starts_with(&format!("!! {ours}")))
    })
    .map(str::to_owned)
    .collect();
    let state = [
        status.join("\n"),
        git(&["rev-parse", "--abbrev-ref", "HEAD"]),
        git(&["rev-parse", "HEAD"]),
        git(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
        ]),
        git(&["config", "--get-all", "remote.origin.fetch"]),
    ]
    .join("\n");
    (entries, state)
}

/// A local commit, a tracked edit and two untracked entries in
/// `checkout`, beside its ignored configs: what an update would discard
/// (decision 40).
fn dirty(checkout: &Path) {
    let git = |args: &[&str]| {
        let _ = sb_ops::testing::git(checkout, args);
    };
    std::fs::write(checkout.join("local.txt"), "mine\n").expect("write");
    git(&["add", "local.txt"]);
    git(&["commit", "--quiet", "-m", "local"]);
    std::fs::write(checkout.join("branch.txt"), "edited\n").expect("write");
    std::fs::write(checkout.join("notes.txt"), "mine\n").expect("write");
    std::fs::create_dir(checkout.join("drafts")).expect("mkdir");
    std::fs::write(checkout.join("drafts/role.yml"), "draft\n").expect("write");
}

/// What `dirty` leaves, as repo's summary words it.
const DIRTY: &str = "1 local commit on 'master', 1 tracked change and 2 untracked files";

/// On a terminal, a checkout with local changes gets its question after
/// its branch's, before any step, naming them (ops decision 40); a no
/// leaves it byte for byte as it was, the answer a notice under its
/// step, its tags rebuilt and `left as is` in what moved, while the
/// other checkout updates as before; a clean one gets no question.
#[tokio::test]
async fn a_declined_local_changes_question_leaves_the_checkout_as_it_is() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    dirty(&world.saltbox());
    upstream(&world);
    let before = snapshot(&world.saltbox());
    let flags = args(&["--migrations", "skip", "--skip-self-update"]);
    let ran = world.run(&flags, Ok(()), &[false], None, &roomy()).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(ran.asked.len(), 1, "{:?}", ran.asked);
    let (shown, question) = ran.asked[0].split_once(" | ").expect("asked");
    assert_eq!(question, "Saltbox: Discard these local changes and update?");
    assert_eq!(
        shown,
        format!(
            "Saltbox: updating to 'master' would discard {DIRTY}:\n  branch.txt\n  drafts/\n  \
             notes.txt\nDeclining leaves Saltbox as it is; the rest of the update goes on."
        )
    );
    assert_eq!(snapshot(&world.saltbox()), before);
    in_order(
        &ran.screen,
        &[
            "Saltbox and Sandbox updated",
            &format!("› Saltbox: Left as is, keeping {DIRTY} (your answer)"),
            "Sandbox repository updated (master)",
            "├── ✓ Updating Saltbox tags cache",
            "├── ✓ Updating Sandbox tags cache",
        ],
    );
    assert!(
        !ran.screen.contains("Saltbox repository updated"),
        "{}",
        ran.screen
    );
    let head = sb_ops::testing::git(&world.saltbox(), &["rev-parse", "HEAD"]);
    assert!(
        ran.lines.contains(&format!(
            "Saltbox  left as is ({}, master, 3 local changes)",
            &head[..7]
        )),
        "{}",
        ran.lines
    );
    assert!(ran.lines.contains("Sandbox  "), "{}", ran.lines);
    // Only Sandbox moved: Sandbox's hint.
    assert!(
        ran.lines.contains("Sandbox's files are updated"),
        "{}",
        ran.lines
    );
    assert_eq!(World::branch(&world.sandbox()).1, "master");
    assert!(world.sandbox().join("upstream.txt").exists());
}

/// A yes discards them: the update runs as before, the answer a notice.
#[tokio::test]
async fn an_accepted_local_changes_question_discards_them() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    dirty(&world.saltbox());
    let flags = args(&["--migrations", "skip", "--skip-self-update"]);
    let ran = world.run(&flags, Ok(()), &[true], None, &roomy()).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(ran.asked.len(), 1, "{:?}", ran.asked);
    in_order(
        &ran.screen,
        &[
            "Saltbox and Sandbox updated",
            &format!("› Saltbox: Discarding {DIRTY} (your answer)"),
            "Saltbox repository updated (master)",
        ],
    );
    for gone in ["local.txt", "notes.txt", "drafts"] {
        assert!(!world.saltbox().join(gone).exists(), "{gone}");
    }
    assert_eq!(World::branch(&world.saltbox()).1, "master");
    // The ignored configs stay.
    assert!(world.saltbox().join("accounts.yml").exists());
}

/// Without a terminal, local changes are refused before any step, naming
/// the checkout, its counts and both flags; nothing ran or changed. With
/// `--discard-local` they are discarded without a question, noted.
#[tokio::test]
async fn without_a_terminal_local_changes_need_a_flag() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    dirty(&world.sandbox());
    let before = snapshot(&world.sandbox());
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    let error = ran.error.expect("refused");
    assert!(
        error.contains(&format!(
            "--discard-local or --skip-git (Sandbox has {DIRTY} that the update would discard)"
        )),
        "{error}"
    );
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
    assert!(!ran.screen.contains("Updating"), "{}", ran.screen);
    assert_eq!(snapshot(&world.sandbox()), before);

    let mut flags = PIPED.to_vec();
    flags.push("--discard-local");
    let ran = world
        .run(
            &args(&flags),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    assert!(
        ran.screen
            .contains(&format!("› Sandbox: Discarding {DIRTY} (--discard-local)")),
        "{}",
        ran.screen
    );
    assert!(!world.sandbox().join("notes.txt").exists());
}

/// Without a terminal, a checkout whose discards git can't read up front
/// (its branch has no upstream to count local commits against) is left
/// out of the refusal, dirty as it is: the refusal names only the other
/// one, and nothing ran or changed.
#[tokio::test]
async fn without_a_terminal_a_checkout_without_an_upstream_is_left_out_of_the_refusal() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    dirty(&world.sandbox());
    dirty(&world.saltbox());
    let _ = sb_ops::testing::git(&world.saltbox(), &["branch", "--unset-upstream", "master"]);
    let before = snapshot(&world.saltbox());
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    let error = ran.error.expect("refused");
    assert!(
        error.contains(&format!(
            "--discard-local or --skip-git (Sandbox has {DIRTY} that the update would discard)"
        )),
        "{error}"
    );
    assert!(!error.contains("Saltbox"), "{error}");
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
    assert_eq!(snapshot(&world.saltbox()), before);
}

/// A question that comes up after a terminal check passed but can't be
/// asked (sb went to the background) is the refusal with the counts,
/// ending the run before any step.
#[tokio::test]
async fn a_local_changes_question_that_cant_be_asked_is_refused() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    dirty(&world.saltbox());
    let flags = args(&["--migrations", "skip", "--skip-self-update"]);
    let ran = world.run(&flags, Ok(()), &[], None, &roomy()).await;
    let error = ran.error.expect("refused");
    assert_eq!(
        error,
        format!(
            "error updating Saltbox: can't ask before discarding local changes: no terminal; \
             answer with --discard-local or --skip-git (Saltbox has {DIRTY} that the update \
             would discard)"
        )
    );
    assert!(world.host.calls().is_empty(), "{:?}", world.host.calls());
}

/// `--skip-git` (ops decision 41): both checkouts byte for byte as they
/// were, off master, dirty and behind their remotes alike, with no
/// terminal and neither a branch flag nor `--migrations`; no question;
/// the runtime, both tags caches rebuilt, the config permissions,
/// validation and completions as before; the announcements a notice;
/// what moved `left as is` for both, no hint; the run log's records.
#[tokio::test]
async fn skip_git_leaves_both_checkouts_as_they_are() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "master");
    dirty(&world.sandbox());
    upstream(&world);
    let before = (snapshot(&world.saltbox()), snapshot(&world.sandbox()));
    let ran = world
        .run(
            &args(&["--skip-git", "--skip-self-update"]),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    assert!(ran.confirmed.is_empty(), "{:?}", ran.confirmed);
    assert_eq!(snapshot(&world.saltbox()), before.0);
    assert_eq!(snapshot(&world.sandbox()), before.1);
    in_order(
        &ran.screen,
        &[
            "Saltbox and Sandbox updated",
            "Ansible virtual environment ready",
            "Saltbox configuration permissions secured",
            "├── ✓ Updating Saltbox tags cache",
            "├── ✓ Updating Sandbox tags cache",
            update::NOT_COMPARED,
            &format!("› {}", update::SEE_THEM),
            "Saltbox configuration validated",
            "Shell completions checked",
        ],
    );
    for absent in [
        "Fetching repository changes",
        "repository updated",
        "new announcements",
    ] {
        assert!(!ran.screen.contains(absent), "{absent}:\n{}", ran.screen);
    }
    assert_eq!(
        world.programs(),
        ["ansible-playbook", "ansible-playbook"],
        "{:?}",
        world.host.calls()
    );
    let head = |path: &Path| sb_ops::testing::git(path, &["rev-parse", "--short=7", "HEAD"]);
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  left as is ({}, develop, no local changes)\n\
             Sandbox  left as is ({}, master, 3 local changes)\n",
            head(&world.saltbox()),
            head(&world.sandbox())
        )
    );
    // Both caches at each checkout's HEAD.
    let cache = TagCache::load(&world.saltbox());
    for (checkout, path) in [
        (Checkout::Saltbox, world.saltbox()),
        (Checkout::Sandbox, world.sandbox()),
    ] {
        let entry = cache
            .entry(&Checkouts::new(&world.saltbox(), None).playbooks(checkout))
            .expect("cached");
        assert_eq!(
            entry.commit,
            sb_ops::testing::git(&path, &["rev-parse", "HEAD"])
        );
    }
}

/// `--skip-git` conflicts with both branch flags and `--discard-local`
/// (clap's error, exit 2), and isn't in help; `--discard-local` is.
#[test]
fn skip_git_conflicts_with_the_flags_it_makes_meaningless() {
    use clap::{CommandFactory as _, Parser as _};
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: UpdateArgs,
    }
    for other in ["--keep-branch", "--reset-branch", "--discard-local"] {
        let err = Cli::try_parse_from(["sb", "--skip-git", other])
            .err()
            .expect("conflict");
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{other}"
        );
        assert_eq!(err.exit_code(), 2);
    }
    let parsed = Cli::try_parse_from(["sb", "--skip-git"]).expect("alone");
    assert!(parsed.args.skip_git);
    assert!(!parsed.args.discard.discard_local);
    let help = Cli::command().render_long_help().to_string();
    assert!(!help.contains("--skip-git"), "{help}");
    assert!(help.contains("--discard-local"), "{help}");
}

/// Declined after a branch answer, the checkout is left on its branch:
/// the branch's notice would say otherwise, so only the answer is noted.
#[tokio::test]
async fn a_checkout_left_as_is_isnt_noted_as_reset_or_updated() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "master");
    std::fs::write(world.saltbox().join("notes.txt"), "mine\n").expect("untracked");
    for flag in ["--keep-branch", "--reset-branch"] {
        let flags = args(&[flag, "--migrations", "skip", "--skip-self-update"]);
        let ran = world.run(&flags, Ok(()), &[false], None, &roomy()).await;
        assert_eq!(ran.error, None, "{flag}: {}", ran.screen);
        assert!(
            ran.screen
                .contains("› Saltbox: Left as is, keeping 1 untracked file (your answer)"),
            "{flag}: {}",
            ran.screen
        );
        for wrong in [
            "Updating the current branch",
            "Reset from branch",
            "Currently on",
        ] {
            assert!(
                !ran.screen.contains(wrong),
                "{flag}, {wrong}: {}",
                ran.screen
            );
        }
        assert_eq!(
            World::branch(&world.saltbox()),
            ("develop".into(), "develop".into())
        );
    }
}

/// A checkout git can't read for its local changes (a corrupt index)
/// fails its own step, untouched, after the other one updated: never
/// "nothing to discard".
#[tokio::test]
async fn a_checkout_git_cant_read_fails_its_own_step_untouched() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    upstream(&world);
    std::fs::write(world.sandbox().join(".git/index"), "not an index").expect("corrupt");
    let head = sb_ops::testing::git(&world.sandbox(), &["rev-parse", "HEAD"]);
    let flags = args(&["--migrations", "skip", "--skip-self-update"]);
    let ran = world.run(&flags, Ok(()), &[], None, &roomy()).await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    in_order(
        &ran.screen,
        &[
            "✗ Saltbox and Sandbox update",
            "error updating Sandbox",
            "Saltbox repository updated (master)",
        ],
    );
    assert!(
        !ran.screen.contains("Sandbox repository updated"),
        "{}",
        ran.screen
    );
    assert_eq!(
        sb_ops::testing::git(&world.sandbox(), &["rev-parse", "HEAD"]),
        head
    );
    assert!(world.saltbox().join("upstream.txt").exists());
}

/// The stand-in `ansible-playbook` for the tag steps (decision 46): each
/// run appends `start <dir> <Saltbox HEAD> <Sandbox HEAD>` to
/// `<meet>/log` (<dir> the last part of its working directory), marks
/// itself started, waits until two runs have started or `ticks` times
/// 0.05 s have passed, appends `end <dir>`, then runs `then` (by default
/// the harness's listing).
fn meeting_stand_in(world: &World, meet: &Path, ticks: u32, then: &str) {
    let head = |path: PathBuf| {
        format!(
            "$(GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null git -c safe.directory='*' \
             -C '{}' rev-parse HEAD)",
            path.display()
        )
    };
    let meet = meet.display();
    let script = format!(
        "name=${{PWD##*/}}\n\
         echo \"start $name {saltbox} {sandbox}\" >> '{meet}/log'\n\
         : > '{meet}/'\"$name.started\"\n\
         i=0\n\
         while [ \"$i\" -lt {ticks} ]; do\n\
           set -- '{meet}'/*.started\n\
           [ $# -ge 2 ] && break\n\
           sleep 0.05\n\
           i=$((i + 1))\n\
         done\n\
         echo \"end $name\" >> '{meet}/log'\n\
         {then}",
        saltbox = head(world.saltbox()),
        sandbox = head(world.sandbox()),
    );
    let _ = world.host.stand_in("ansible-playbook", &script);
}

/// The last part of a checkout's path, as the stand-in names it.
fn dir_name(path: &Path) -> String {
    path.file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned()
}

/// Both tag listings start only once both checkouts' git steps have
/// ended (decision 46): each sees Saltbox's and Sandbox's new HEADs. On 2
/// physical cores they run at once, on 1 in turn; the tree and what
/// moved are the same either way.
#[tokio::test]
async fn the_tag_listings_start_after_both_pulls_at_once_on_two_cores() {
    let _spawns = SPAWNS.lock().await;
    for (cores, ticks) in [(2, 400), (1, 4)] {
        let world = World::new("master", "master");
        world.cores.set(Some(cores));
        let meet = tempfile::tempdir().expect("meet");
        meeting_stand_in(
            &world,
            meet.path(),
            ticks,
            &sb_ops::testing::list_tags_script(),
        );
        let (saltbox_before, sandbox_before) = (short(&world.saltbox()), short(&world.sandbox()));
        upstream(&world);
        let ran = world
            .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(ran.error, None, "{cores}: {}", ran.screen);
        let git = |path: PathBuf| sb_ops::testing::git(&path, &["rev-parse", "HEAD"]);
        let heads = format!("{} {}", git(world.saltbox()), git(world.sandbox()));
        let (saltbox, sandbox) = (dir_name(&world.saltbox()), dir_name(&world.sandbox()));
        let log = std::fs::read_to_string(meet.path().join("log")).expect("log");
        let log: Vec<&str> = log.lines().collect();
        let start = |name: &str| format!("start {name} {heads}");
        let end = |name: &str| format!("end {name}");
        if cores == 2 {
            assert_eq!(log.len(), 4, "{log:?}");
            let mut starts = log[..2].to_vec();
            starts.sort_unstable();
            let mut want = vec![start(&saltbox), start(&sandbox)];
            want.sort_unstable();
            assert_eq!(starts, want, "both at once, after both pulls");
            assert!(
                log[2..].iter().all(|line| line.starts_with("end ")),
                "{log:?}"
            );
        } else {
            assert_eq!(
                log,
                [
                    start(&saltbox),
                    end(&saltbox),
                    start(&sandbox),
                    end(&sandbox)
                ],
                "in turn, after both pulls"
            );
        }
        in_order(
            &ran.screen,
            &[
                "├── ✓ Saltbox and Sandbox updated",
                "│   ├── ✓ Saltbox repository updated (master)",
                "│   ├── ✓ Sandbox repository updated (master)",
                "├── ✓ Updating Saltbox tags cache",
                "├── ✓ Updating Sandbox tags cache",
                "Checked for new announcements",
            ],
        );
        // Neither tag step is a sub-step any more.
        assert!(
            ran.screen
                .lines()
                .filter(|line| line.contains("tags cache"))
                .all(|line| line.starts_with("├── ")),
            "{}",
            ran.screen
        );
        assert_eq!(
            ran.lines,
            format!(
                "\nSaltbox  {saltbox_before} → {}\nSandbox  {sandbox_before} → {}\n\n{SALTBOX_HINT}",
                short(&world.saltbox()),
                short(&world.sandbox())
            ),
            "{cores}"
        );
    }
}

/// At once, a Saltbox listing that fails after Sandbox's has failed is
/// still shown first, and the run fails; both pulls finished, so both
/// ranges show, without tags or the hint (decisions 38 and 46).
#[tokio::test]
async fn at_once_saltboxs_tag_failure_comes_first() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.cores.set(Some(2));
    let sandbox = dir_name(&world.sandbox());
    let meet = tempfile::tempdir().expect("meet");
    meeting_stand_in(
        &world,
        meet.path(),
        400,
        &format!(
            "if [ \"$name\" = {sandbox} ]; then echo 'sandbox broke' >&2; exit 5; fi\n\
             sleep 0.5; echo 'saltbox broke' >&2; exit 4"
        ),
    );
    upstream(&world);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    in_order(
        &ran.screen,
        &[
            "├── ✓ Saltbox and Sandbox updated",
            "✗ Updating Saltbox tags cache",
            "saltbox broke",
            "✗ Updating Sandbox tags cache",
            "sandbox broke",
        ],
    );
    assert!(ran.lines.contains("\nSaltbox  "), "{}", ran.lines);
    assert!(ran.lines.contains("\nSandbox  "), "{}", ran.lines);
    assert!(!ran.lines.contains("sb install"), "{}", ran.lines);
}

/// Ctrl-C while both listings run at once: both get SIGTERM and both are
/// waited for before the run ends; the run is interrupted.
#[tokio::test]
async fn ctrl_c_during_both_tag_listings_stops_and_reaps_both() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.cores.set(Some(2));
    let meet = tempfile::tempdir().expect("meet");
    let dir = meet.path().display();
    meeting_stand_in(
        &world,
        meet.path(),
        0,
        &format!(
            "trap 'echo term > \"{dir}/$name.term\"; exit 143' TERM\n\
             echo $$ > \"{dir}/$name.pid.tmp\" && mv \"{dir}/$name.pid.tmp\" \"{dir}/$name.pid\"\n\
             while :; do sleep 0.05; done"
        ),
    );
    let names = [dir_name(&world.saltbox()), dir_name(&world.sandbox())];
    *world.ctrl_c_once.borrow_mut() = names
        .iter()
        .map(|name| meet.path().join(format!("{name}.pid")))
        .collect();
    upstream(&world);
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(ran.requested.is_some(), "{}", ran.screen);
    for name in &names {
        assert!(
            meet.path().join(format!("{name}.term")).exists(),
            "{name}'s listing got SIGTERM"
        );
        let pid = std::fs::read_to_string(meet.path().join(format!("{name}.pid"))).expect("pid");
        assert!(
            // Checks only whether this test's own spawned listing PID has exited.
            !Path::new(&format!("/proc/{}", pid.trim())).exists(),
            "{name}'s listing is gone"
        );
    }
}

/// A line appended to `file`.
fn append(file: &Path, line: &str) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .expect("events");
    writeln!(file, "{line}").expect("an event");
}

/// Each checkout's fetch goes through a wrapper of `git-upload-pack` (its
/// `remote.origin.uploadpack`), which appends `start <repo>` to
/// `<meet>/log`, waits until both fetches have started or `ticks` times
/// 0.05 s have passed, then appends `end <repo>` and serves the fetch.
fn meeting_fetches(world: &World, meet: &Path, ticks: u32) {
    let saltbox_remote = world.sb.saltbox_remote.url.trim_start_matches("file://");
    let dir = meet.display();
    let script = meet.join("upload-pack");
    sb_cli_core::testing::write_program(
        &script,
        format!(
            "#!/bin/sh
             case \"$*\" in *'{saltbox_remote}'*) name=saltbox ;; *) name=sandbox ;; esac
             echo \"start $name\" >> '{dir}/log'
             : > '{dir}/'\"$name.started\"
             i=0
             while [ \"$i\" -lt {ticks} ]; do
               [ -e '{dir}/saltbox.started' ] && [ -e '{dir}/sandbox.started' ] && break
               sleep 0.05
               i=$((i + 1))
             done
             echo \"end $name\" >> '{dir}/log'
             exec git-upload-pack \"$@\"
"
        ),
    );
    for checkout in [world.saltbox(), world.sandbox()] {
        let _ = sb_ops::testing::git(
            &checkout,
            &[
                "config",
                "remote.origin.uploadpack",
                &script.display().to_string(),
            ],
        );
    }
}

/// Both checkouts' git phases (ops spec, step 7; decision 46): at once on
/// 2 physical cores (each fetch sees the other start), in turn on 1
/// (Saltbox's fetch ends before Sandbox's starts); the same tree either
/// way, Saltbox's repository step drawn first.
#[tokio::test]
async fn both_git_phases_run_at_once_on_two_cores_in_turn_on_one() {
    let _spawns = SPAWNS.lock().await;
    for (cores, ticks) in [(2, 400), (1, 4)] {
        let world = World::new("master", "master");
        world.cores.set(Some(cores));
        let meet = tempfile::tempdir().expect("meet");
        meeting_fetches(&world, meet.path(), ticks);
        upstream(&world);
        let ran = world
            .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert_eq!(ran.error, None, "{cores}: {}", ran.screen);
        let log = std::fs::read_to_string(meet.path().join("log")).expect("log");
        let log: Vec<&str> = log.lines().collect();
        if cores == 2 {
            assert_eq!(log.len(), 4, "{log:?}");
            assert!(
                log[..2].iter().all(|line| line.starts_with("start ")),
                "{log:?}"
            );
            assert!(
                log[2..].iter().all(|line| line.starts_with("end ")),
                "{log:?}"
            );
        } else {
            assert_eq!(
                log,
                [
                    "start saltbox",
                    "end saltbox",
                    "start sandbox",
                    "end sandbox"
                ]
            );
        }
        in_order(
            &ran.screen,
            &[
                "├── ✓ Saltbox and Sandbox updated",
                "│   ├── ✓ Saltbox repository updated (master)",
                "│   │   ├── ✓ Fetching repository changes",
                "│   ├── ✓ Sandbox repository updated (master)",
                "│   │   ├── ✓ Fetching repository changes",
                "Ansible virtual environment ready",
                "├── ✓ Saltbox configuration permissions secured",
                "├── ✓ Updating Saltbox tags cache",
            ],
        );
        assert_eq!(
            (
                World::branch(&world.saltbox()).0,
                World::branch(&world.sandbox()).0
            ),
            ("master".to_owned(), "master".to_owned())
        );
    }
}

/// Every question for both checkouts is asked before either checkout's
/// git phase starts a fetch (ops spec, step 7): no git child of one
/// checkout waits on the other's question, both branch questions and
/// Sandbox's local changes question included.
#[tokio::test]
async fn every_question_is_asked_before_any_fetch() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("develop", "develop");
    world.cores.set(Some(2));
    dirty(&world.sandbox());
    let meet = tempfile::tempdir().expect("meet");
    meeting_fetches(&world, meet.path(), 400);
    *world.events.borrow_mut() = Some(meet.path().join("log"));
    upstream(&world);
    let flags = args(&["--migrations", "skip", "--skip-self-update"]);
    // Reset both to master, then discard Sandbox's local changes.
    let ran = world
        .run(&flags, Ok(()), &[true, true, true], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let log = std::fs::read_to_string(meet.path().join("log")).expect("log");
    let log: Vec<&str> = log.lines().collect();
    let asks = log.iter().filter(|line| line.starts_with("ask ")).count();
    assert_eq!(asks, 3, "{log:?}");
    assert!(
        log[..asks].iter().all(|line| line.starts_with("ask ")),
        "a fetch before a question: {log:?}"
    );
    assert_eq!(log.len(), asks + 4, "both fetches, at once: {log:?}");
}

/// At once, a failed git phase lets the other run to its end, is drawn in
/// its place (Saltbox's first) and stops the run before the runtime and
/// any listing; the pull that finished is named, without the hint
/// (decisions 38 and 46).
#[tokio::test]
async fn at_once_a_failed_git_phase_stops_before_any_listing() {
    let _spawns = SPAWNS.lock().await;
    for failing in [Checkout::Saltbox, Checkout::Sandbox] {
        let world = World::new("master", "master");
        world.cores.set(Some(2));
        upstream(&world);
        let (broken, other) = match failing {
            Checkout::Saltbox => (world.saltbox(), world.sandbox()),
            Checkout::Sandbox => (world.sandbox(), world.saltbox()),
        };
        let other_before = short(&other);
        let _ = sb_ops::testing::git(
            &broken,
            &[
                "remote",
                "set-url",
                "origin",
                "file:///nonexistent/remote.git",
            ],
        );
        let ran = world
            .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
            .await;
        assert!(ran.error.is_some(), "{failing:?}: {}", ran.screen);
        let (failed, done) = match failing {
            Checkout::Saltbox => (
                "✗ Updating Saltbox repository",
                "✓ Sandbox repository updated",
            ),
            Checkout::Sandbox => (
                "✓ Saltbox repository updated",
                "✗ Updating Sandbox repository",
            ),
        };
        in_order(
            &ran.screen,
            &["✗ Updating Saltbox and Sandbox", failed, done],
        );
        for absent in ["Ansible virtual environment", "tags cache", "permissions"] {
            assert!(!ran.screen.contains(absent), "{absent}: {}", ran.screen);
        }
        let name = match failing {
            Checkout::Saltbox => "Sandbox",
            Checkout::Sandbox => "Saltbox",
        };
        assert_eq!(
            ran.lines,
            format!("\n{name:<9}{other_before} → {}\n", short(&other)),
            "{failing:?}"
        );
    }
}

/// Ctrl-C while both checkouts fetch at once: both fetches are stopped
/// (their group gets SIGTERM), and the run ends interrupted before the
/// runtime and any listing.
#[tokio::test]
async fn ctrl_c_during_both_fetches_stops_both() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.cores.set(Some(2));
    upstream(&world);
    let meet = tempfile::tempdir().expect("meet");
    let saltbox_remote = world.sb.saltbox_remote.url.trim_start_matches("file://");
    let dir = meet.path().display();
    let script = meet.path().join("upload-pack");
    sb_cli_core::testing::write_program(
        &script,
        format!(
            "#!/bin/sh\n\
             case \"$*\" in *'{saltbox_remote}'*) name=saltbox ;; *) name=sandbox ;; esac\n\
             trap 'echo term > \"{dir}/$name.term\"; exit 143' TERM\n\
             : > '{dir}/'\"$name.started\"\n\
             while :; do sleep 0.05; done\n"
        ),
    );
    for checkout in [world.saltbox(), world.sandbox()] {
        let _ = sb_ops::testing::git(
            &checkout,
            &[
                "config",
                "remote.origin.uploadpack",
                &script.display().to_string(),
            ],
        );
    }
    *world.ctrl_c_once.borrow_mut() = ["saltbox", "sandbox"]
        .iter()
        .map(|name| meet.path().join(format!("{name}.started")))
        .collect();
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(ran.requested.is_some(), "{}", ran.screen);
    for name in ["saltbox", "sandbox"] {
        assert!(
            meet.path().join(format!("{name}.term")).exists(),
            "{name}'s fetch got SIGTERM: {}",
            ran.screen
        );
    }
    for absent in ["Ansible virtual environment", "tags cache"] {
        assert!(!ran.screen.contains(absent), "{absent}: {}", ran.screen);
    }
}

/// Ctrl-C while Sandbox's fetch still runs at once, Saltbox's pull already
/// finished: Saltbox's pull is still recorded, and what moved names it
/// (decision 38), though the run ends interrupted.
#[tokio::test]
async fn ctrl_c_after_saltboxs_pull_still_names_it() {
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    world.cores.set(Some(2));
    upstream(&world);
    let saltbox_before = short(&world.saltbox());
    let meet = tempfile::tempdir().expect("meet");
    let dir = meet.path().display();
    let script = meet.path().join("upload-pack");
    sb_cli_core::testing::write_program(
        &script,
        format!(
            "#!/bin/sh\n\
             : > '{dir}/sandbox.started'\n\
             while :; do sleep 0.05; done\n"
        ),
    );
    let _ = sb_ops::testing::git(
        &world.sandbox(),
        &[
            "config",
            "remote.origin.uploadpack",
            &script.display().to_string(),
        ],
    );
    // Once Sandbox's fetch hangs and Saltbox's step has ended (its reset,
    // ownership step and HEAD read): its line is on the screen.
    *world.ctrl_c_once.borrow_mut() = vec![
        meet.path().join("sandbox.started"),
        world.saltbox().join("upstream.txt"),
    ];
    *world.ctrl_c_shown.borrow_mut() = Some("✓ Saltbox repository updated (master)".to_owned());
    let ran = world
        .run(&args(&PIPED), Err("piped".to_owned()), &[], None, &roomy())
        .await;
    assert!(ran.error.is_some(), "{}", ran.screen);
    assert!(ran.requested.is_some(), "{}", ran.screen);
    assert!(
        ran.screen.contains("✓ Saltbox repository updated (master)"),
        "{}",
        ran.screen
    );
    assert_eq!(
        ran.lines,
        format!(
            "\nSaltbox  {saltbox_before} → {}\n",
            short(&world.saltbox())
        ),
        "{}",
        ran.screen
    );
}

/// A staged edit whose file was put back to HEAD's content on disk
/// (`MM`): without a terminal the update is refused naming
/// `--discard-local`, and HEAD, the index's version and the worktree stay
/// as they were; declined at a terminal, the same; `--discard-local`
/// still resets it.
#[tokio::test]
async fn a_staged_edit_the_worktree_undoes_is_kept_without_consent() {
    use sb_ops::testing::git;
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "master");
    let checkout = world.sandbox();
    std::fs::write(checkout.join("branch.txt"), "important edit\n").expect("stage");
    let _ = git(&checkout, &["add", "branch.txt"]);
    std::fs::write(checkout.join("branch.txt"), "master\n").expect("undo on disk");
    assert_eq!(git(&checkout, &["status", "--porcelain"]), "MM branch.txt");
    let head = git(&checkout, &["rev-parse", "HEAD"]);
    let kept = |ran: &Ran| {
        assert_eq!(
            git(&checkout, &["show", ":branch.txt"]),
            "important edit",
            "{}",
            ran.screen
        );
        assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(checkout.join("branch.txt")).expect("worktree"),
            "master\n"
        );
    };
    let ran = world
        .run(
            &args(&PIPED),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    kept(&ran);
    let error = ran.error.expect("refused");
    assert!(
        error.contains(
            "--discard-local or --skip-git (Sandbox has 1 tracked change that the update would \
             discard)"
        ),
        "{error}"
    );
    let ran = world
        .run(&args(&PIPED), Ok(()), &[false], None, &roomy())
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    kept(&ran);
    let mut flags = PIPED.to_vec();
    flags.push("--discard-local");
    let ran = world
        .run(
            &args(&flags),
            Err("no terminal".to_owned()),
            &[],
            None,
            &roomy(),
        )
        .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(git(&checkout, &["show", ":branch.txt"]), "master");
}

/// Sandbox's branch deleted on its remote and kept (`--keep-branch`):
/// refused, saying its upstream is gone, never "already up to date".
#[tokio::test]
async fn a_kept_branch_deleted_on_the_remote_is_refused() {
    use sb_ops::testing::git;
    let _spawns = SPAWNS.lock().await;
    let world = World::new("master", "develop");
    let _ = git(
        &world.sb.sandbox_remote.work(),
        &["push", "--quiet", "origin", "--delete", "develop"],
    );
    let flags = args(&[
        "--keep-branch",
        "--migrations",
        "skip",
        "--skip-self-update",
    ]);
    let ran = world
        .run(&flags, Err("no terminal".to_owned()), &[], None, &roomy())
        .await;
    let error = ran.error.expect("refused");
    assert!(
        ran.screen.contains(
            "Sandbox: branch 'develop' tracks origin/develop, which is no longer on the remote"
        ),
        "{error}\n{}",
        ran.screen
    );
    assert_eq!(World::branch(&world.sandbox()).0, "develop");
}
