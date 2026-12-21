//! `sb branch <name>` through the built binary (ops spec, "`sb branch
//! <name>` and `sb branch-sandbox <name>`"): its help and arguments as any
//! run, and the switch end to end on a Saltbox checkout of a local
//! `file://` remote in a temp dir, found through `SB_SALTBOX_DIR`, owned
//! by accounts.yml's user afterwards (root runs: `SB_TEST_ROOT=1`, logging
//! under the test's directory). No test reaches a network remote or a real
//! checkout.

use crate::common;
use crate::processes::{KillOnDrop, StandIn, gone, wait_for};
use crate::raw_pty;
use crate::root_gate;

use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rustix::process::{Pid, Signal, kill_process};
use sb_cli_core::testing::ChildOutput;
use sb_python_env::testing::{ROOT_VAR, Tree};
use sb_release::testing::BASES_VARIABLE;

/// What a switch runs besides git (ops spec, the branch commands' steps 4
/// and 5): python-env's stand-in tree with a healthy venv for Saltbox's
/// runtime, its fake GitHub's bases for the release client a test build
/// needs, and a stand-in ansible-playbook for the tags; with Saltbox's
/// safe.directory entry for root's git (repo spec, assumption 2) in the
/// environment's config, as the checkout is the Saltbox user's after the
/// switch.
struct Tools {
    tree: Tree,
    ansible: PathBuf,
    no_config: PathBuf,
}

impl Tools {
    fn new(dir: &Path) -> Self {
        let tree = Tree::new();
        let _ = tree.healthy();
        let ansible = sb_ops::testing::ansible_playbook(&dir.join("stand-ins"));
        let no_config = dir.join("empty.gitconfig");
        std::fs::write(&no_config, "").expect("empty git config");
        Self {
            tree,
            ansible,
            no_config,
        }
    }

    /// The built sb with the tools. sb's git reads none of the host's git
    /// settings (a URL rewrite, `pull.rebase`), as sb-repo's tests' stand-in
    /// git: its global and system config files are an empty file of the
    /// test's
    /// (<https://git-scm.com/docs/git#Documentation/git.txt-GITCONFIGGLOBAL>),
    /// the per-user ignore and attributes files' default place, under
    /// `XDG_CONFIG_HOME`, a directory that doesn't exist
    /// (<https://git-scm.com/docs/git-config#Documentation/git-config.txt-coreexcludesFile>),
    /// and no setting comes through the environment but the one below.
    fn sb(&self) -> Command {
        let mut cmd = common::sb();
        cmd.env(ROOT_VAR, self.tree.root.path())
            .env(BASES_VARIABLE, self.tree.bases())
            .env("SB_ANSIBLE_PLAYBOOK", &self.ansible)
            .env("GIT_CONFIG_GLOBAL", &self.no_config)
            .env("GIT_CONFIG_SYSTEM", &self.no_config)
            .env("XDG_CONFIG_HOME", self.no_config.with_file_name("no-xdg"))
            .env_remove("GIT_CONFIG")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "safe.directory")
            .env("GIT_CONFIG_VALUE_0", "*");
        cmd
    }
}

/// `git <args>` in `dir`, which must succeed; its stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        // None of the host's git settings, as branch_sandbox.rs's helper:
        // GIT_CONFIG_GLOBAL and GIT_CONFIG_SYSTEM set to /dev/null skip
        // its config files (git 2.32+):
        // https://git-scm.com/docs/git#Documentation/git.txt-GITCONFIGGLOBAL
        // The ignore and attributes files are read without any config,
        // from $XDG_CONFIG_HOME/git, unless these name others:
        // https://git-scm.com/docs/git-config#Documentation/git-config.txt-coreexcludesFile
        .args(["-c", "core.excludesFile=/dev/null"])
        .args(["-c", "core.attributesFile=/dev/null"])
        .args(["-c", "user.name=sb", "-c", "user.email=sb"])
        .args(["-c", "init.defaultBranch=master"])
        // The checkout belongs to nobody after the switch; Saltbox gives
        // root's git a safe.directory entry for it (repo spec,
        // assumption 2), the test this one-off option.
        .args(["-c", "safe.directory=*"])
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
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A single-branch Saltbox checkout of a remote with `master` and
/// `develop`, accounts.yml in it naming `user` (ignored, as Saltbox's
/// .gitignore has it, so the reset keeps it); the checkout and develop's
/// commit.
fn saltbox(dir: &Path, user: &str) -> (PathBuf, String) {
    let remote = dir.join("remote.git");
    let work = dir.join("work");
    git(
        dir,
        &["init", "--quiet", "--bare", remote.to_str().expect("utf-8")],
    );
    git(dir, &["init", "--quiet", work.to_str().expect("utf-8")]);
    std::fs::write(work.join(".gitignore"), "accounts.yml\n").expect("write");
    std::fs::write(work.join("saltbox.yml"), "master\n").expect("write");
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "first"]);
    let url = format!("file://{}", remote.display());
    git(&work, &["remote", "add", "origin", &url]);
    git(&work, &["push", "--quiet", "origin", "master"]);
    git(&work, &["checkout", "--quiet", "-b", "develop"]);
    std::fs::write(work.join("saltbox.yml"), "develop\n").expect("write");
    git(&work, &["commit", "--quiet", "-am", "develop"]);
    git(&work, &["push", "--quiet", "origin", "develop"]);
    let develop = git(&work, &["rev-parse", "develop"]);
    let root = dir.join("saltbox");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            "-b",
            "master",
            &url,
            root.to_str().expect("utf-8"),
        ],
    );
    std::fs::write(
        root.join("accounts.yml"),
        format!("user:\n  name: {user}\n"),
    )
    .expect("accounts");
    (root, develop)
}

#[test]
fn help_is_sb_gos_and_the_name_is_required() {
    common::sb()
        .args(["branch", "--help", "--color=never"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Change the branch used by Saltbox",
        ));
    common::sb().arg("branch").assert().code(2);
    common::sb().args(["branch", "a", "b"]).assert().code(2);
}

#[test]
fn saltbox_is_switched_and_owned_by_the_saltbox_user() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, develop) = saltbox(dir.path(), "nobody");
    tools
        .sb()
        .args(["branch", "develop", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .success()
        .stderr(
            predicate::str::contains("Saltbox repository switched to develop")
                .and(predicate::str::contains(
                    "Saltbox repository updated (develop)",
                ))
                .and(predicate::str::contains(
                    "Ansible virtual environment ready",
                ))
                .and(predicate::str::contains("Updating Saltbox tags cache")),
        );
    let cache = sb_ansible::TagCache::load(&root);
    let entry = cache
        .entry(&sb_ansible::Repo::saltbox(&root))
        .expect("the tags cached");
    assert_eq!(entry.commit, develop);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), develop);
    assert_eq!(
        git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "develop"
    );
    // The ignored accounts.yml stays (the reset never cleans ignored
    // files), and the tree is the Saltbox user's: nobody's uid on Ubuntu
    // (base-passwd).
    assert!(root.join("accounts.yml").exists());
    let owner = |path: &Path| std::fs::symlink_metadata(path).expect("stat").uid();
    for path in [
        root.clone(),
        root.join("saltbox.yml"),
        root.join(".git/HEAD"),
    ] {
        assert_eq!(owner(&path), 65534, "{}", path.display());
    }
}

#[test]
fn a_refused_name_fails_before_anything_changes() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    let before = git(&root, &["rev-parse", "HEAD"]);
    let refspec = git(&root, &["config", "--get-all", "remote.origin.fetch"]);
    tools
        .sb()
        .args(["branch", "--color=never", "--", "-x"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("'-x' is not a valid branch name"));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    // The refspec isn't widened either: the first thing a switch changes.
    assert_eq!(
        git(&root, &["config", "--get-all", "remote.origin.fetch"]),
        refspec
    );
    assert_ne!(std::fs::symlink_metadata(&root).expect("stat").uid(), 65534);
}

#[test]
fn a_missing_user_fails_before_anything_changes() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    let before = git(&root, &["rev-parse", "HEAD"]);
    let refspec = git(&root, &["config", "--get-all", "remote.origin.fetch"]);
    std::fs::write(root.join("accounts.yml"), "other: 1\n").expect("accounts");
    tools
        .sb()
        .args(["branch", "develop", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "user section not found in accounts.yml",
        ));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&root, &["config", "--get-all", "remote.origin.fetch"]),
        refspec
    );
    assert_ne!(std::fs::symlink_metadata(&root).expect("stat").uid(), 65534);
}

#[test]
fn a_branch_missing_on_the_remote_fails_and_changes_nothing() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    let before = git(&root, &["rev-parse", "HEAD"]);
    tools
        .sb()
        .args(["branch", "no-such-branch", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "branch 'no-such-branch' doesn't exist on Saltbox's remote",
        ));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
}

/// `cmd` (sb, with its tools' environment) in a session of its own
/// (util-linux's `setsid`): no terminal, whatever the test runner has;
/// sb's test environment applied, then `cmd`'s on top.
fn without_terminal(cmd: &Command) -> Command {
    let mut detached = Command::new("/usr/bin/setsid");
    detached
        .arg("-w")
        .arg(cmd.get_program())
        .args(cmd.get_args());
    common::apply_sb_env(&mut detached);
    for (name, value) in cmd.get_envs() {
        let _ = match value {
            Some(value) => detached.env(name, value),
            None => detached.env_remove(name),
        };
    }
    detached
}

/// A tracked edit and an untracked file in the checkout: what a switch
/// would discard (ops decision 42).
fn dirty(root: &Path) {
    std::fs::write(root.join("saltbox.yml"), "edited\n").expect("edit");
    std::fs::write(root.join("notes.txt"), "mine\n").expect("untracked");
}

/// Local changes, no terminal: refused before anything changes, naming
/// them and `--discard-local`; with it, discarded and switched, noted.
#[test]
fn local_changes_need_discard_local_without_a_terminal() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, develop) = saltbox(dir.path(), "nobody");
    dirty(&root);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let mut cmd = tools.sb();
    cmd.args(["branch", "develop", "--color=never"])
        .env("SB_SALTBOX_DIR", &root);
    without_terminal(&cmd)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "answer with --discard-local (Saltbox has 1 tracked change and 1 untracked file \
             that the switch would discard)",
        ));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        std::fs::read_to_string(root.join("saltbox.yml")).expect("kept"),
        "edited\n"
    );
    assert!(root.join("notes.txt").exists());

    cmd.arg("--discard-local");
    without_terminal(&cmd)
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Saltbox: Discarding 1 tracked change and 1 untracked file (--discard-local)",
        ));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), develop);
    assert!(!root.join("notes.txt").exists());
}

/// A switch discarding local changes drops the checkout's tags cache
/// entry before the reset, as `update` does (ops spec, step 9a): switched
/// to the branch it is on, HEAD doesn't move, so an entry left in place
/// by a failed rebuild would still pass as fresh for the discarded tree.
#[test]
fn a_switch_that_discards_drops_the_tags_cache_entry_first() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    // Ignored, as Saltbox's .gitignore has it, so the reset's clean keeps
    // the cache file.
    std::fs::write(
        root.join(".git/info/exclude"),
        format!("/{}\n", sb_ansible::CACHE_FILE),
    )
    .expect("exclude");
    tools
        .sb()
        .args(["branch", "master", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .success();
    let saltbox = sb_ansible::Repo::saltbox(&root);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let entry = sb_ansible::TagCache::load(&root).entry(&saltbox);
    assert_eq!(entry.expect("the tags cached").commit, head);
    // A switch that discards nothing and fails keeps it.
    tools
        .sb()
        .args(["branch", "missing", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .assert()
        .code(1);
    let kept = sb_ansible::TagCache::load(&root).entry(&saltbox);
    assert_eq!(kept.expect("the entry kept").commit, head);
    dirty(&root);
    // The rebuild fails: a stand-in ansible-playbook that lists nothing.
    let failing = dir.path().join("failing").join("ansible-playbook");
    std::fs::create_dir_all(failing.parent().expect("dir")).expect("dir");
    sb_cli_core::testing::write_program(&failing, "#!/bin/sh\nexit 1\n");
    let mut cmd = tools.sb();
    cmd.args(["branch", "master", "--discard-local", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .env("SB_ANSIBLE_PLAYBOOK", &failing);
    without_terminal(&cmd).assert().code(1);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert!(!root.join("notes.txt").exists());
    assert_eq!(sb_ansible::TagCache::load(&root).entry(&saltbox), None);
}

/// A second signal while git ignores the first one's SIGTERM: sb ends at
/// once, and exec's forced-exit hook SIGKILLs git's group rather than
/// leave it running (exec spec, "sb's forced exit"). The hook is `main`'s,
/// for every command; `branch` stands for those that don't name it.
#[test]
fn a_second_signal_kills_a_stuck_git() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let pid_file = dir.path().join("git.pid");
    sb_cli_core::testing::write_program(
        &bin.join("git"),
        format!(
            "#!/bin/sh\ntrap '' TERM INT\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    // Prepends the test's stand-in directory ahead of the inherited PATH.
    let own = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&own)))
        .expect("a PATH");
    let logs = dir.path().join("logs");
    let output = ChildOutput::new(dir.path(), "sb");
    let mut cmd = tools.sb();
    cmd.args(["branch", "develop", "--color=never"])
        .env("SB_SALTBOX_DIR", &root)
        .env("SB_LOG_DIR", &logs)
        .env("PATH", path)
        .stdin(Stdio::null());
    output.attach(&mut cmd);
    let log = || std::fs::read_to_string(logs.join("sb.log")).unwrap_or_default();
    let mut sb = KillOnDrop(cmd.spawn().expect("start sb"), None);
    let pid = i32::try_from(sb.0.id()).ok().and_then(Pid::from_raw);
    let pid = pid.expect("sb's pid");
    let stuck = StandIn(
        wait_for(|| std::fs::read_to_string(&pid_file).ok()?.trim().parse().ok())
            .unwrap_or_else(|| panic!("git never ran\n{}{output}", log())),
    );
    kill_process(pid, Signal::INT).expect("first signal");
    // The second only once sb has acted on the first, so the two can't be
    // read as one: exec's SIGTERM to git's group is in the run log.
    wait_for(|| log().contains("SIGTERM to the child's group").then_some(()))
        .unwrap_or_else(|| panic!("no SIGTERM to git\n{}{output}", log()));
    assert!(!gone(stuck.0), "git ignores SIGTERM");
    kill_process(pid, Signal::INT).expect("second signal");
    let status = sb.0.wait().expect("sb's end");
    assert_eq!(
        status.signal(),
        Some(Signal::INT.as_raw()),
        "{status:?}\n{output}"
    );
    assert!(
        wait_for(|| gone(stuck.0).then_some(())).is_some(),
        "git was left running\n{}{output}",
        log()
    );
    // By the hook, not by exec's own end of the grace, whose line comes
    // before its SIGKILL. The hook's own line may be missing: it logs after
    // its kills, and sb can see git's end and be gone before that.
    assert!(
        !log().contains("sb_exec::group: SIGKILL to the child's group"),
        "{}{output}",
        log()
    );
}

/// On a terminal the question on the alternate screen; `n` switches
/// nothing, sb ends well after its warning, the checkout as it was.
#[test]
fn on_a_terminal_a_no_switches_nothing() {
    if !root_gate::requested() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let tools = Tools::new(dir.path());
    let (root, _) = saltbox(dir.path(), "nobody");
    dirty(&root);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let mut cmd = tools.sb();
    cmd.args(["branch", "develop", "--color=never"])
        .env("SB_SALTBOX_DIR", &root);
    let mut pty = raw_pty::Pty::spawn(&cmd);
    let question = "Saltbox: Discard these local changes and switch to 'develop'?";
    assert!(pty.showing(question), "{}", pty.text());
    pty.send(b"n\r");
    let status = pty.exit();
    let text = pty.text();
    assert!(status.success(), "{text}");
    for line in [
        "Saltbox: switching to 'develop' would discard 1 tracked change and 1 untracked file:",
        "  saltbox.yml",
        "  notes.txt",
        "Declining leaves Saltbox as it is; nothing is switched.",
        "warning: Saltbox left as is: not switched to 'develop' (your answer)",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!text.contains("Switching Saltbox repository"), "{text}");
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert!(root.join("notes.txt").exists());
}
