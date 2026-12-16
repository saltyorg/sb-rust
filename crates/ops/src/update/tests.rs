use super::*;

/// The closing line after a replacement (decision 51): the tree's
/// warning mark, `!` in Warn's colour, on a colour theme, then the text
/// plain; no escape code at all on the plain theme (piped, `NO_COLOR`,
/// where anstream's stderr strips them anyway).
#[test]
fn the_rerun_line_is_a_warning_on_its_own_line() {
    use sb_cli_core::theme::{Palette, Profile, Theme};
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    // The default palette's Warn, 0xF5B55B, as a true-colour foreground.
    assert_eq!(
        rerun_line(&theme),
        "\u{1b}[38;2;245;181;91m!\u{1b}[0m Re-run the update command to update Saltbox"
    );
    assert_eq!(
        rerun_line(&Theme::plain()),
        "! Re-run the update command to update Saltbox"
    );
}

/// git in `dir` on no configuration but its own (as the `testing`
/// module's git), its stdout trimmed.
fn git(dir: &Path, args: &[&str]) -> String {
    let child = sb_cli_core::fork_lock::forking(|| {
        std::process::Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=sb", "-c", "user.email=sb"])
            .args(["-c", "init.defaultBranch=master"])
            .args(["-c", "safe.directory=*"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("LC_ALL", "C")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
    })
    .expect("spawn git");
    let out = child.wait_with_output().expect("git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A clean clone of a one-commit `master`, tracking its remote.
fn clean_checkout(dir: &Path) -> PathBuf {
    git(dir, &["init", "--quiet", "--bare", "remote.git"]);
    let remote = format!("file://{}", dir.join("remote.git").display());
    git(dir, &["clone", "--quiet", &remote, "checkout"]);
    let checkout = dir.join("checkout");
    std::fs::write(checkout.join("file"), "x").expect("file");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "one"]);
    git(&checkout, &["push", "--quiet", "origin", "master"]);
    checkout
}

/// A git phase that failed with its new HEAD unreadable (`.git/HEAD`
/// garbage, invented): the checkout is recorded with its old commit,
/// its range ends in `unknown`, and it gets the pointer although its
/// announcements file reads the same as before.
#[tokio::test]
async fn an_unreadable_head_after_a_failed_phase_still_gets_the_pointer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkout = clean_checkout(dir.path());
    let checkouts = Checkouts::new(&checkout, None);
    let file = announcements::own_file(Checkout::Saltbox, &checkouts);
    std::fs::write(&file, "announcements: []\n").expect("announcements");
    let before = vec![(Checkout::Saltbox, announcements::load(&file))];
    let repo = Repo::open("Saltbox", &checkout).expect("open");
    let old = git(&checkout, &["rev-parse", "HEAD"]);
    std::fs::write(checkout.join(".git/HEAD"), "garbage\n").expect("HEAD");
    let mut tags = TagCache::load(dir.path());
    let mut pulled = Vec::new();
    let mut cache = Cache {
        tags: &mut tags,
        pulled: &mut pulled,
    };
    let options = sb_term_ui::Options {
        target: sb_term_ui::Target::InMemory {
            term: indicatif::InMemoryTerm::new(40, 200),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut steps = Runner::start("sb update", &shutdown, None, options);
    steps
        .step(Labels::new("Failing", "Failed"), async |step| {
            failed_pull(
                step,
                &mut cache,
                Checkout::Saltbox,
                &repo,
                old.clone(),
                None,
            )
            .await;
            Ok(())
        })
        .await
        .expect("step");
    uncompared(&checkouts, &before, &[], &mut pulled);
    let short = &old[..7];
    assert_eq!(
        moved::render(&pulled, false, &theme::Theme::plain()),
        format!(
            "\nSaltbox  {short} → unknown\n  Announcements not compared; to see them:\n    \
             sb announcements preview --repo saltbox --since {short}\n"
        )
    );
}

/// A voided record still in place (its removal failed: decision 54)
/// is written over with this run's HEAD before its pull, not kept as
/// the oldest commit not compared; a record not voided is kept.
#[tokio::test]
async fn a_voided_record_left_in_place_is_written_over() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("var/lib/sb");
    let path = since::path(&state, Checkout::Saltbox);
    // Invented commit ids.
    let (voided, old, later) = ("3".repeat(40), "4".repeat(40), "5".repeat(40));
    since::write(&path, &voided).expect("record");
    let options = sb_term_ui::Options {
        target: sb_term_ui::Target::InMemory {
            term: indicatif::InMemoryTerm::new(40, 200),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut steps = Runner::start("sb update", &shutdown, None, options);
    steps
        .step(Labels::new("Recording", "Recorded"), async |step| {
            assert!(remember(step, &state, Checkout::Saltbox, &old, true));
            assert!(!remember(step, &state, Checkout::Saltbox, &later, false));
            Ok(())
        })
        .await
        .expect("step");
    assert_eq!(since::read(&path), Ok(Some(old)));
}

/// Once the question is answered, a kept record stays, its commit
/// not compared, and a used one goes.
#[tokio::test]
async fn a_kept_record_survives_the_answered_question() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("var/lib/sb");
    let (kept, used) = (
        since::path(&state, Checkout::Saltbox),
        since::path(&state, Checkout::Sandbox),
    );
    // Invented commit ids.
    let (c, d) = ("6".repeat(40), "7".repeat(40));
    since::write(&kept, &c).expect("Saltbox's record");
    since::write(&used, &d).expect("Sandbox's record");
    let options = sb_term_ui::Options {
        target: sb_term_ui::Target::InMemory {
            term: indicatif::InMemoryTerm::new(40, 200),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut steps = Runner::start("sb update", &shutdown, None, options);
    let records = [
        (Checkout::Saltbox, Recorded::Kept(c.clone())),
        (Checkout::Sandbox, Recorded::Used(d)),
    ];
    clear_records(&mut steps, &state, &records);
    assert_eq!(since::read(&kept), Ok(Some(c)));
    assert_eq!(since::read(&used), Ok(None));
}

/// A kept record's checkout ([`Recorded::Kept`]) was compared with
/// the file before its pull, not the record's: the pointer names the
/// kept commit though the file reads the same now. A record used,
/// with the file the same, gets none.
#[test]
fn a_kept_record_gets_the_pointer_whatever_the_file_says() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkouts = Checkouts::new(dir.path(), None);
    let file = announcements::own_file(Checkout::Saltbox, &checkouts);
    std::fs::write(&file, "announcements: []\n").expect("announcements");
    let before = vec![(Checkout::Saltbox, announcements::load(&file))];
    // Invented commit ids.
    let (old, new, kept) = ("1".repeat(40), "2".repeat(40), "3".repeat(40));
    for (record, pointer) in [
        (Recorded::Kept(kept.clone()), Some(kept.clone())),
        (Recorded::Used(kept.clone()), None),
    ] {
        let mut pulled = vec![Moved {
            checkout: Checkout::Saltbox,
            old: old.clone(),
            new: Some(new.clone()),
            tags: None,
            left: None,
            uncompared: None,
        }];
        let records = vec![(Checkout::Saltbox, record.clone())];
        uncompared(&checkouts, &before, &records, &mut pulled);
        assert_eq!(pulled[0].uncompared, pointer, "{record:?}");
    }
}

/// A record whose check in git is stopped (the token cancelled; past
/// repo's read limit the same) is kept, not used: a warning names it
/// and how to stop that, and nothing is removed.
#[tokio::test]
async fn a_stopped_check_keeps_the_record() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkout = clean_checkout(dir.path());
    let repo = Repo::open("Saltbox", &checkout).expect("open");
    let state = dir.path().join("var/lib/sb");
    let path = since::path(&state, Checkout::Saltbox);
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    since::write(&path, &commit).expect("record");
    let mut planned = Planned {
        notices: Vec::new(),
        warnings: Vec::new(),
        git: Git::Update("master".to_owned()),
        discards: false,
        voided: false,
    };
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let (record, read) =
        recorded_before(&repo, &state, Checkout::Saltbox, &mut planned, &cancelled).await;
    assert_eq!(record, Recorded::Kept(commit.clone()));
    assert!(read.is_none());
    let [warning] = planned.warnings.as_slice() else {
        panic!("{:?}", planned.warnings);
    };
    let start = format!("Saltbox: comparison record {} not used (", path.display());
    assert!(warning.starts_with(&start), "{warning}");
    assert!(
        warning.ends_with(
            "and the record kept for the next update (remove it to stop this warning and \
             the re-offer)"
        ),
        "{warning}"
    );
    assert_eq!(since::read(&path), Ok(Some(commit)));
}

/// A check that says nothing about the record keeps it, as a stopped
/// one does: git that can't be run (the program missing), and a HEAD
/// git can't read (a stand-in git refusing `rev-parse HEAD`, words
/// invented) after the record's file was read.
#[tokio::test]
async fn a_check_git_cant_answer_keeps_the_record() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkout = clean_checkout(dir.path());
    let state = dir.path().join("var/lib/sb");
    let path = since::path(&state, Checkout::Saltbox);
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    let refusing = dir.path().join("git-refusing-head");
    // Written by a child, under the fork lock: one written in place
    // can fail to run with ETXTBSY (`write_program`'s comment).
    sb_cli_core::testing::write_program(
        &refusing,
        "#!/bin/sh\ncase \"$*\" in\n  \"rev-parse HEAD\") echo 'fatal: invented' >&2; exit 128 \
         ;;\nesac\nexec git \"$@\"\n",
    );
    let opened = || Repo::open("Saltbox", &checkout).expect("open");
    let missing = dir.path().join("no-such-git");
    for (repo, cause) in [
        (
            opened().with_git(&missing),
            format!("(could not run {}: ", missing.display()),
        ),
        (
            opened().with_git(&refusing),
            "(error occurred while trying to get the git commit hash: ".to_owned(),
        ),
    ] {
        since::write(&path, &commit).expect("record");
        let mut planned = Planned {
            notices: Vec::new(),
            warnings: Vec::new(),
            git: Git::Update("master".to_owned()),
            discards: false,
            voided: false,
        };
        let token = CancellationToken::new();
        let (record, read) =
            recorded_before(&repo, &state, Checkout::Saltbox, &mut planned, &token).await;
        assert_eq!(record, Recorded::Kept(commit.clone()), "{repo:?}");
        assert!(read.is_none());
        let [warning] = planned.warnings.as_slice() else {
            panic!("{:?}", planned.warnings);
        };
        let start = format!(
            "Saltbox: comparison record {} not used {cause}",
            path.display()
        );
        assert!(warning.starts_with(&start), "{warning}");
        assert!(
            warning.ends_with(
                "and the record kept for the next update (remove it to stop this warning \
                 and the re-offer)"
            ),
            "{warning}"
        );
        assert_eq!(since::read(&path), Ok(Some(commit.clone())));
    }
}

/// `plan` for the clean checkout at `path` on master, with
/// `--discard-local` and what the up-front check read (`read`): the
/// notices planned. sb's own git, in the test process's environment,
/// which the gate's test runs give no host git configuration
/// (check.sh's `no_git_config`).
async fn planned(path: &Path, read: Option<UpFront>) -> Vec<String> {
    let opened = Opened {
        repo: Repo::open("Sandbox", path).expect("open"),
        current: "master".to_owned(),
    };
    let answers = Answers {
        branch: None,
        discard_local: true,
        skip_git: false,
    };
    let never =
        |_: &str, _: &str, _: &'static str| -> Result<bool, PromptError> { panic!("asked") };
    let (_, planned) = plan(Ok(opened), read, answers, never, &Shutdown::new())
        .await
        .expect("planned")
        .expect("read");
    planned.notices
}

/// What the up-front check would have read for `branch`: one
/// untracked file, which the clean checkout doesn't have.
fn one_untracked(branch: &str) -> UpFront {
    UpFront {
        branch: branch.to_owned(),
        discards: Discards {
            branch: branch.to_owned(),
            changes: sb_repo::Changes {
                tracked: Vec::new(),
                untracked: vec!["notes.txt".to_owned()],
            },
            ..Discards::default()
        },
    }
}

/// update's flags from `args`, as clap parses them.
fn flags(args: &[&str]) -> UpdateArgs {
    use clap::Parser as _;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: UpdateArgs,
    }
    Cli::try_parse_from([&["sb", "--migrations", "skip"], args].concat())
        .expect("parses")
        .args
}

#[tokio::test]
async fn without_a_terminal_the_up_front_check_hands_on_what_it_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkout = clean_checkout(dir.path());
    let opened = || -> anyhow::Result<Opened> {
        Ok(Opened {
            repo: Repo::open("Saltbox", &checkout)?,
            current: "master".to_owned(),
        })
    };
    let (saltbox, missing) = (opened(), Err(anyhow::anyhow!("not opened")));
    let shutdown = Shutdown::new();
    let clean = UpFront {
        branch: "master".to_owned(),
        discards: Discards {
            branch: "master".to_owned(),
            ..Discards::default()
        },
    };
    let no_terminal = || Some("no terminal".to_owned());
    let read = up_front(&flags(&[]), no_terminal(), [&saltbox, &missing], &shutdown)
        .await
        .expect("nothing to refuse");
    assert_eq!(read, [Some(clean), None]);
    // On a terminal, or with `--discard-local`, nothing is read.
    for (args, terminal) in [(&[][..], None), (&["--discard-local"][..], no_terminal())] {
        let read = up_front(&flags(args), terminal, [&saltbox, &missing], &shutdown)
            .await
            .expect("nothing to refuse");
        assert_eq!(read, [None, None]);
    }
}

#[tokio::test]
async fn the_up_front_read_is_used_for_its_branch_not_read_again() {
    let dir = tempfile::tempdir().expect("tempdir");
    let checkout = clean_checkout(dir.path());
    // Used: its untracked file is the notice, though the checkout is
    // clean.
    assert_eq!(
        planned(&checkout, Some(one_untracked("master"))).await,
        ["Sandbox: Discarding 1 untracked file (--discard-local)"]
    );
    // Read for another branch, or not read: read again, clean.
    assert_eq!(
        planned(&checkout, Some(one_untracked("develop"))).await,
        Vec::<String>::new()
    );
    assert_eq!(planned(&checkout, None).await, Vec::<String>::new());
}

/// A viewer that fails names the migrations its new announcements
/// offered, in a warning notice of the tree, then ends the run with
/// its own error; closed with `q`, nothing is named.
#[tokio::test]
async fn a_failed_viewer_names_the_pending_migrations() {
    let announcement = |tag: &str| Announcement {
        date: "2026-11-01".to_owned(),
        title: "Invented".to_owned(),
        migration: announcements::Migration {
            required: true,
            tag: tag.to_owned(),
        },
        ..Announcement::default()
    };
    let shown = [
        (Checkout::Saltbox, vec![announcement("migrate-a")]),
        (Checkout::Sandbox, vec![announcement("migrate-b")]),
    ];
    let term = indicatif::InMemoryTerm::new(40, 200);
    let options = sb_term_ui::Options {
        target: sb_term_ui::Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut steps = Runner::start("sb update", &shutdown, None, options);
    steps
        .step(Labels::new("Checking", "Checked"), async |_| Ok(()))
        .await
        .expect("step");
    left_viewer(Ok(sb_tui::Ending::Quit), &shown, &mut steps).expect("closed");
    let failed = left_viewer(Err(anyhow::anyhow!("no screen")), &shown, &mut steps);
    assert_eq!(failed.expect_err("failed").to_string(), "no screen");
    steps.finish();
    let screen = term.contents();
    assert!(
        screen.contains(
            "! Migrations interrupted; to run by hand: sb install migrate-a, sb install \
             sandbox-migrate-b"
        ),
        "{screen}"
    );
    assert_eq!(
        screen.matches("Migrations interrupted").count(),
        1,
        "{screen}"
    );
}

fn pending(repo: Checkout, tag: &str) -> Pending {
    Pending {
        repo,
        tag: tag.to_owned(),
        date: "2026-11-17".to_owned(),
    }
}

/// Each migration as the `sb install` line that runs it: routed back
/// through `sb install`'s own rule (sb-ansible's `Routed::route`),
/// each line lands in its checkout with its tag.
#[test]
fn migrations_are_the_lines_that_run_them() {
    assert_eq!(by_hand(&[]), "");
    let left = [
        pending(Checkout::Saltbox, "migrate-a"),
        pending(Checkout::Sandbox, "migrate-c"),
    ];
    let text = by_hand(&left);
    let tags: Vec<String> = text
        .split(", ")
        .map(|line| {
            line.strip_prefix("sb install ")
                .expect("an sb install line")
                .to_owned()
        })
        .collect();
    let routed = sb_ansible::Routed::route(&tags);
    assert_eq!(routed.saltbox, ["migrate-a"]);
    assert_eq!(routed.sandbox, ["migrate-c"]);
    assert_eq!(routed.saltbox_mod, Vec::<String>::new());
}
