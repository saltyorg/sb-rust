//! `sb update` (ops spec, "`sb update`"; sb-go's cmd/update.go; module
//! build M84 and M85): before anything changes, the checkouts' branches
//! read, the up-front flag check and the disk space; then self-update,
//! the branch questions, Saltbox (its runtime and tags), the config
//! permissions, Sandbox (its tags), the new announcements (tui's viewer
//! on a terminal, inline piped; M87), their migrations (M86), and
//! validation, then completion's refresh (M87).

use std::cell::LazyCell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use sb_ansible::{Ansible, RunArgs, StartedListing, TagCache, Tags};
use sb_cli_core::cancel::{CancellationToken, Shutdown};
use sb_cli_core::exit::{self, Exit};
use sb_cli_core::theme;
use sb_config::run::Settings;
use sb_exec::Ending;
use sb_host::disk::Disk;
use sb_python_env::{Env, reconcile_runtime};
use sb_release::{Outcome, Releases, SelfUpdate};
use sb_repo::{Answer, Choice, Discards, Repo, RepoError, branch_choice};
use sb_term_ui::{Labels, PromptError, Runner, Step};

use crate::announcements::{self, Announcement, Pending};
use crate::branch::{self, Resolved};
pub use crate::branch::{BRANCH_FLAGS, BranchFlags};
use crate::completions::{self, Refresh};
use crate::discard::{self, Decision, DiscardFlag, Purpose};
use crate::moved::{self, Left, Moved, TagDiff};
use crate::{Checkout, Checkouts, configs, hooks, since};

/// The branch `update` resets to, unless the user keeps another (sb-go's
/// `"master"`).
pub const DEFAULT_BRANCH: &str = "master";

/// The warning that closes the run after self-update replaced sb
/// (sb-go's words; [`rerun_line`]).
pub const RERUN: &str = "Re-run the update command to update Saltbox";

/// The question before the migrations run, all or none (sb-go's).
pub const MIGRATIONS_QUESTION: &str = "Run all migration tags?";

/// The flags that answer the local changes question (ops decision 40).
pub const DISCARD_FLAGS: &str = "--discard-local or --skip-git";

/// The announcements step's ending under `--skip-git` (ops decision 41).
pub const NOT_COMPARED: &str = "Announcements not compared (--skip-git)";

/// Its one notice: where to see them.
pub const SEE_THEM: &str = "To see them: sb announcements preview --since <ref>";

/// The local changes question's words in update, for the update to
/// `doing` (`updating to 'master'`).
fn purpose(doing: &str) -> Purpose<'_> {
    Purpose {
        doing,
        then: "update",
        declined: "the rest of the update goes on",
        work: "update",
        flags: DISCARD_FLAGS,
    }
}

// `sb update`'s flags: sb-go's but `-v` (ops decision 18), persistent as
// there (`global`), and `--migrations` (decision 19).
// Not a doc comment: clap's derive would take it as the command's
// description, over the variant's (sb's `Command` defers it).
#[derive(clap::Args, Debug, Clone)]
pub struct UpdateArgs {
    #[command(flatten)]
    pub branch_flags: BranchFlags,
    /// Skip CLI self-update check
    #[arg(long, global = true)]
    pub skip_self_update: bool,
    #[command(flatten)]
    pub discard: DiscardFlag,
    /// Leave both checkouts as they are and update everything else
    // Hidden, for developers (ops decision 41): no fetch, reset, clean,
    // checkout, submodule update or branch question. With a branch flag
    // or `--discard-local`, clap's parse error, exit 2:
    // <https://docs.rs/clap/4.6.7/clap/struct.Arg.html#method.conflicts_with_all>.
    #[arg(
        long,
        global = true,
        hide = true,
        conflicts_with_all = ["keep_branch", "reset_branch", "discard_local"]
    )]
    pub skip_git: bool,
    /// Run or skip the migrations new announcements name, without asking
    // Required without a terminal: its question comes after the checkouts
    // have moved, and the next run can't ask it again (ops decision 19).
    #[arg(long, global = true, value_enum, value_name = "run|skip")]
    pub migrations: Option<Migrations>,
    /// Check the Ansible virtual environment's files against their
    /// records, and its Python against sb's manifest; rebuild what differs
    // Hidden while its cost is tried on real hosts (python-env decision
    // 25): unhiding it is dropping `hide`.
    #[arg(long, global = true, hide = true)]
    pub verify_venv: bool,
}

/// The answer to the migrations question.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Migrations {
    /// Run every migration tag the new announcements name.
    Run,
    /// Run none, naming them in a warning.
    Skip,
}

/// The up-front check (ops spec, "`sb update`", step 1; decided.md D-Q4):
/// on a terminal (`no_terminal` is `None`) nothing is needed. Without one
/// (`no_terminal` says why, term-ui's `can_ask`'s reason), a branch flag
/// when a checkout is off master (`off_master`: each checkout's name and
/// branch), `--migrations` always, and [`DISCARD_FLAGS`] when a checkout
/// has local changes its update would discard (`dirty`: each checkout's
/// name and repo's summary of them; decision 40).
///
/// # Errors
///
/// One text naming each missing flag and why, after why no question can
/// be asked.
pub fn missing_answers(
    no_terminal: Option<&str>,
    off_master: &[(&str, &str)],
    branch: Option<Answer>,
    migrations: Option<Migrations>,
    dirty: &[(&str, String)],
) -> Result<(), String> {
    let Some(reason) = no_terminal else {
        return Ok(());
    };
    let mut missing = Vec::new();
    if branch.is_none() && !off_master.is_empty() {
        let why: Vec<String> = off_master
            .iter()
            .map(|(name, current)| {
                format!("{name} is on branch '{current}', not '{DEFAULT_BRANCH}'")
            })
            .collect();
        missing.push(format!("{BRANCH_FLAGS} ({})", why.join("; ")));
    }
    if migrations.is_none() {
        missing.push(
            "--migrations run or --migrations skip (its question comes after the checkouts \
             have moved, and the next run can't ask it again)"
                .to_owned(),
        );
    }
    if !dirty.is_empty() {
        missing.push(discard::dirty_flags(dirty, "update", DISCARD_FLAGS));
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "can't ask sb update's questions: {reason}; answer them with {}",
        missing.join(", and ")
    ))
}

/// What update runs with.
#[derive(Debug)]
pub struct Update<'a> {
    /// The Saltbox root (Saltbox's checkout, its config and tags cache)
    /// and Sandbox's checkout.
    pub checkouts: &'a Checkouts,
    /// host's disk checks, and the paths they check (`/`, the appdata
    /// path, `/srv`).
    pub disk: &'a Disk,
    pub disk_paths: &'a [PathBuf],
    /// The release client for self-update.
    pub releases: &'a Releases,
    /// Self-update with its answer given; `None` for `--skip-self-update`.
    pub self_update: Option<SelfUpdate<'a>>,
    /// The flags.
    pub args: &'a UpdateArgs,
    /// python-env's layout, release client and programs: Saltbox's runtime.
    pub python: &'a Env<'a>,
    /// `ansible-playbook`, for the tags caches and the migrations.
    pub ansible: &'a Ansible,
    /// How many checkouts' git phases run at once (ops spec, step 7);
    /// `None` is host's rule, one per physical core sb may run on.
    pub git_at_once: Option<std::num::NonZeroUsize>,
    /// validate-config's settings, its root this one.
    pub settings: &'a Settings,
    /// The directory motd.yml's migration backs the original up into.
    pub backups: &'a Path,
    /// Whether stdout is a terminal: the new announcements in tui's
    /// viewer then, else inline (ops spec, "Shown").
    pub stdout_terminal: bool,
    /// The completion refresh after validation (step 12).
    pub completions: Refresh<'a>,
}

/// A checkout opened and its branch read, before any step.
struct Opened {
    repo: Repo,
    current: String,
}

/// `sb update`, in sb-go's order with the spec's changes, on one tree
/// (`runner`, started by its first step, printed once when the run ends:
/// ops decision 39, term-ui decision 14):
///
/// 1. both checkouts opened and their branches read, then
///    [`missing_answers`] with `terminal` (term-ui's `can_ask`) for the
///    checkouts that could be read;
/// 2. host's disk check of `disk_paths`;
/// 3. self-update's steps: replaced, the run ends here with a requested
///    exit 0, the tree printed, then a blank line and [`RERUN`]'s
///    warning on `lines` (decision 51);
/// 4. the branch questions, Saltbox's then Sandbox's ([`branch::resolve`]:
///    `ask`, on the alternate screen in sb, the tree paused over it),
///    each answer a notice under its checkout's step, each followed by
///    its local changes question ([`discard::decide`], decision 40);
///    under `--skip-git` none, both checkouts left as they are;
/// 5. each checkout's announcements read (no apt refresh of its own:
///    ops decision 49); "Updating Saltbox and Sandbox" (both fetches and
///    resets, at once where the host has the cores, then Saltbox's
///    runtime: decision 46); "Securing Saltbox configuration permissions"; the tags caches
///    when a commit moved or none are cached; "Checking for new
///    announcements". A checkout that couldn't be opened or read fails
///    the checkouts' step (`error updating <Repo>: ...`), Sandbox's after
///    Saltbox's git phase, as sb-go's `requireDirectory` does;
/// 6. the new announcements: on stdout's terminal tui's viewer (the tree
///    paused over it), every entry that applies marked new or not, else
///    the new ones inline; then their [`migrations`];
/// 7. validate-config's checks (sb-config's `run`), then the completion
///    refresh ([`completions`], a failure a warning), after a failed
///    validation too (a run stopped before it skips it);
/// 8. the tree printed, then what moved, on `lines` (ops spec, "What
///    moved, and the closing hint"): each checkout whose pull finished,
///    and the closing hint when the run ended well; after a failure from
///    step 5 on too, without the hint (decision 38), and, when it came
///    before the announcements were compared, the command that shows a
///    moved checkout's changed announcements ([`uncompared`]).
///
/// # Errors
///
/// A refusal before any step (its text), self-update's failure (`error
/// during self-update: ...`), an unanswered question, or a failed step's
/// quiet `Exit` (its block shown in the tree), the completion refresh's
/// included when Ctrl-C or a signal stops it.
pub async fn run(
    update: &Update<'_>,
    terminal: Result<(), String>,
    mut ask: impl FnMut(&str, &str, &'static str) -> Result<bool, PromptError>,
    confirm: impl FnOnce(&str, &str) -> Result<bool, PromptError>,
    runner: impl FnOnce() -> Runner,
    shutdown: &Shutdown,
    lines: &mut impl Write,
) -> anyhow::Result<()> {
    let token = shutdown.token();
    let open = async |checkout: Checkout, path: &Path| -> anyhow::Result<Opened> {
        let repo = Repo::open(checkout.name(), path)?;
        let current = repo.current_branch(&token).await?;
        Ok(Opened { repo, current })
    };
    let saltbox = open(Checkout::Saltbox, update.checkouts.path(Checkout::Saltbox)).await;
    let sandbox = open(Checkout::Sandbox, update.checkouts.path(Checkout::Sandbox)).await;
    let answer = update.args.branch_flags.answer();
    let (skip_git, discard_local) = (update.args.skip_git, update.args.discard.discard_local);
    // Under `--skip-git` nothing is asked (decision 41).
    let [saltbox_read, sandbox_read] = if skip_git {
        [None, None]
    } else {
        up_front(update.args, terminal.err(), [&saltbox, &sandbox], shutdown).await?
    };
    update.disk.check_disk_space(update.disk_paths)?;
    // One tree for the run (decision 39), started by its first step:
    // self-update's, or the checkouts', so a run refused at a branch
    // question with no self-update draws no title. std's `LazyCell`
    // (<https://doc.rust-lang.org/std/cell/struct.LazyCell.html#method.force_mut>),
    // as ansible's `LazyRunner`.
    let mut tree = LazyCell::new(runner);
    if let Some(self_update) = update.self_update {
        let outcome =
            sb_release::self_update(update.releases, self_update, LazyCell::force_mut(&mut tree))
                .await
                .context("error during self-update")?;
        if matches!(outcome, Outcome::Updated(_)) {
            // The new sb isn't run in this process (sb-go 1123432): the
            // run ends successfully here, as sb-go's `Shutdown(ctx, 0)`.
            let _ = shutdown.request(0);
            // The tree printed first, then a blank line and the warning
            // as the run's last line, where it isn't lost among the steps
            // (decision 51).
            drop(tree);
            tracing::warn!(text = RERUN, "warning");
            write_line(lines, "")?;
            return write_line(lines, &rerun_line(theme::current()));
        }
    }
    // A question on the alternate screen, the tree (when self-update
    // started it) paused over it (decision 39).
    let mut asked =
        |tree: &mut LazyCell<Runner, _>, shown: &str, question: &str, flag: &'static str| {
            if let Some(steps) = LazyCell::get_mut(tree) {
                steps.pause_over();
            }
            ask(shown, question, flag)
        };
    let answers = Answers {
        branch: answer,
        discard_local,
        skip_git,
    };
    let saltbox = plan(
        saltbox,
        saltbox_read,
        answers,
        |shown: &str, question: &str, flag: &'static str| asked(&mut tree, shown, question, flag),
        shutdown,
    )
    .await?;
    let sandbox = plan(
        sandbox,
        sandbox_read,
        answers,
        |shown: &str, question: &str, flag: &'static str| asked(&mut tree, shown, question, flag),
        shutdown,
    )
    .await?;
    // What moved, once the tree is printed, whatever ended the run (ops
    // spec, "What moved, and the closing hint"): the checkouts whose pull
    // finished, the hint only after a finished run (decision 38).
    let mut pulled = Vec::new();
    let result = checkouts_onward(
        update,
        [saltbox, sandbox],
        confirm,
        LazyCell::force_mut(&mut tree),
        shutdown,
        lines,
        &mut pulled,
    )
    .await;
    // The tree, printed once, at the run's end (decision 39).
    drop(tree);
    let block = moved::render(&pulled, result.is_ok(), theme::current());
    let written = if block.is_empty() {
        Ok(())
    } else {
        // `lines` is anstream's stderr in sb: plain when colour is off.
        lines
            .write_all(block.as_bytes())
            .and_then(|()| lines.flush())
            .map_err(|err| exit::output_error(err).into())
    };
    result.and(written)
}

/// [`RERUN`] as the run's closing line (decision 51), with the look of a
/// warning notice in the tree: the `!` mark painted in `theme`'s Warn as
/// the tree paints it (term-ui's `paint`), then the text. Written on
/// `lines`, anstream's stderr in sb, which strips the colour when stderr
/// isn't a terminal or colour is off
/// (<https://docs.rs/anstream/1.0.0/anstream/struct.AutoStream.html>), so
/// it is painted here as for a terminal.
fn rerun_line(theme: &theme::Theme) -> String {
    let mark = sb_term_ui::style::paint(theme, theme::Role::Warn, true, "!");
    format!("{mark} {RERUN}")
}

/// The up-front check before any step ([`missing_answers`]), for the
/// checkouts that could be read: each off master, and, without a
/// terminal (`no_terminal`, why not) and `--discard-local`, each whose
/// branch is decided and whose update would discard local changes
/// (decision 40). What it read for each checkout, in `checkouts`' order,
/// so its question in [`plan`] doesn't read it again.
///
/// # Errors
///
/// [`missing_answers`]' refusal.
async fn up_front(
    args: &UpdateArgs,
    no_terminal: Option<String>,
    checkouts: [&anyhow::Result<Opened>; 2],
    shutdown: &Shutdown,
) -> anyhow::Result<[Option<UpFront>; 2]> {
    let answer = args.branch_flags.answer();
    let opened: Vec<&Opened> = checkouts
        .into_iter()
        .filter_map(|opened| opened.as_ref().ok())
        .collect();
    // Off master is what repo's `branch_choice` would ask about.
    let off_master: Vec<(&str, &str)> = opened
        .iter()
        .filter(|opened| branch_choice(&opened.current, DEFAULT_BRANCH, None) == Choice::Ask)
        .map(|opened| (opened.repo.name(), opened.current.as_str()))
        .collect();
    let mut read = [None, None];
    if no_terminal.is_some() && !args.discard.discard_local {
        for (slot, opened) in read.iter_mut().zip(checkouts) {
            let Ok(opened) = opened else { continue };
            let branch = match branch_choice(&opened.current, DEFAULT_BRANCH, answer) {
                Choice::Use(branch) | Choice::Keep(branch) => branch,
                Choice::Ask => continue,
            };
            *slot = discard::read(&opened.repo, &opened.current, &branch, shutdown)
                .await
                .map(|discards| UpFront { branch, discards });
        }
    }
    // A read is there only for a checkout that opened: its name.
    let dirty: Vec<(&str, String)> = read
        .iter()
        .zip(checkouts)
        .filter_map(|(read, opened)| Some((read.as_ref()?, opened.as_ref().ok()?)))
        .filter(|(read, _)| !read.discards.is_empty())
        .map(|(read, opened)| (opened.repo.name(), read.discards.summary()))
        .collect();
    missing_answers(
        no_terminal.as_deref(),
        &off_master,
        answer,
        args.migrations,
        &dirty,
    )
    .map_err(anyhow::Error::msg)?;
    Ok(read)
}

/// What the up-front check read of a checkout: what an update to
/// `branch` would discard.
#[derive(Debug, PartialEq, Eq)]
struct UpFront {
    branch: String,
    discards: Discards,
}

/// update's steps once the questions are answered (`run`'s 5 to 7), each
/// checkout whose pull finished recorded in `pulled`.
///
/// # Errors
///
/// As `run`'s, from its step 5 on.
async fn checkouts_onward(
    update: &Update<'_>,
    [mut saltbox, mut sandbox]: [anyhow::Result<(Repo, Planned)>; 2],
    confirm: impl FnOnce(&str, &str) -> Result<bool, PromptError>,
    steps: &mut Runner,
    shutdown: &Shutdown,
    lines: &mut impl Write,
    pulled: &mut Vec<Moved>,
) -> anyhow::Result<()> {
    let skip_git = update.args.skip_git;
    // No `apt-get update` here (ops decision 49): nothing in update
    // installs with apt; the deadsnakes cleanup refreshes for itself.
    // Each checkout's announcements before its pull (sb-go reads both
    // here, after its apt refresh); none under `--skip-git`, which
    // compares none.
    // A checkout to update whose comparison record holds a commit (an
    // earlier run ended before comparing) is compared from that commit's
    // file instead (decision 54).
    let state = &update.python.layout.state;
    let token = shutdown.token();
    let mut before: Vec<(Checkout, announcements::Before)> = Vec::new();
    // Each updated checkout's record, as this run found it.
    let mut records: Vec<(Checkout, Recorded)> = Vec::new();
    for (checkout, opened) in [
        (Checkout::Saltbox, &mut saltbox),
        (Checkout::Sandbox, &mut sandbox),
    ] {
        if skip_git {
            break;
        }
        let recorded = match opened {
            Ok((repo, planned)) if matches!(planned.git, Git::Update(_)) => {
                let (record, read) = recorded_before(repo, state, checkout, planned, &token).await;
                planned.voided = record == Recorded::Voided;
                records.push((checkout, record));
                read
            }
            _ => None,
        };
        let read = recorded.unwrap_or_else(|| {
            announcements::load(&announcements::own_file(checkout, update.checkouts))
        });
        before.push((checkout, read));
    }
    // What was read, kept for a run that ends before the comparison.
    let kept = before.clone();
    let found = async {
        let mut tags = TagCache::load(update.checkouts.root());
        let mut cache = Cache {
            tags: &mut tags,
            pulled,
        };
        // Both checkouts' git phases, then Saltbox's runtime (step 7),
        // the permissions (step 8), and only then, nothing having failed,
        // the tag caches (step 9a, decision 46).
        let dues = checkouts_step(steps, [saltbox, sandbox], update, &mut cache).await?;
        secure_step(steps, update.checkouts.root()).await?;
        tag_steps(steps, &mut cache, update.ansible, shutdown, dues).await?;
        if skip_git {
            // The step says so, its one notice where to see them
            // (decision 41): nothing is compared, so nothing is shown or
            // offered.
            let labels = Labels::new("Checking for new announcements", NOT_COMPARED);
            steps
                .step(labels, async |step| {
                    tracing::info!(reason = "--skip-git", "announcements not compared");
                    step.info(SEE_THEM);
                    Ok(())
                })
                .await?;
            return Ok(announcements::Found {
                shown: Vec::new(),
                listed: Vec::new(),
            });
        }
        // One run's context: the resolver's inputs are read once, if at all.
        let context = announcements::conditions::Context::new(update.checkouts);
        announcements::compare(steps, update.checkouts, &context, before, None).await
    }
    .await;
    let announcements::Found { shown, listed } = match found {
        Ok(found) => found,
        Err(err) => {
            uncompared(update.checkouts, &kept, &records, pulled);
            return Err(err.into());
        }
    };
    // After the step that found them (ops spec, "Shown"): on stdout's
    // terminal the viewer, on the alternate screen over the paused tree
    // (decision 39), its every entry that applies, the new ones marked
    // (tui spec, "The announcement viewer", Input); piped, the new ones
    // inline on stdout (decision 24), the tree paused below them, since
    // stderr may be the terminal the pipe's reader shows them on.
    if !shown.is_empty() {
        if update.stdout_terminal {
            steps.pause_over();
            let ending = announcements::view(announcements::viewer_entries(listed), shutdown).await;
            left_viewer(ending, &shown, steps)?;
        } else {
            steps.pause_below();
            announcements::show(&shown)?;
        }
    }
    // The records go once the question is answered (or wasn't needed):
    // an interrupted one keeps them, so the next update offers its
    // migrations again (decision 54). One kept ([`Recorded::Kept`])
    // stays: what it holds wasn't compared.
    let settled = |steps: &mut Runner| clear_records(steps, state, &records);
    migrations(update, &shown, confirm, settled, steps, shutdown, lines).await?;
    let validated = sb_config::run::run(steps, update.settings, update.backups).await;
    // Then the completion refresh, under a step of its own, a failure a
    // warning (step 12), after a failed validation too: a host just moved
    // from sb-go gets sb's completion files even when its configuration
    // fails sb's checks (sb-go's update returned before its refresh).
    // A run stopped before it (Ctrl-C, a signal) skips it: term-ui starts
    // no step once the run's token is cancelled (term-ui's
    // `no_step_starts_after_a_cancel`).
    let refreshed = completions::refresh(steps, &update.completions).await;
    validated.context("error validating Saltbox configuration")?;
    Ok(refreshed?)
}

/// The run ended before the announcements were compared (ops spec,
/// "What moved, and the closing hint"): each checkout whose pull moved
/// it and whose announcements file now differs from what was read before
/// it (`before`; one that couldn't be read, then or now, may differ; so
/// may one whose record was kept, which `before` wasn't read from) is
/// marked in `pulled` with the commit they are new since (its record's,
/// in `records`, when it was compared from or kept: [`Recorded::since`];
/// else its HEAD before the pull), so the block names the command that
/// shows them, and the run log records it with the full commit (after a
/// hangup the log is all that's left). The next update offers them too,
/// from the checkout's comparison record (decision 54).
fn uncompared(
    checkouts: &Checkouts,
    before: &[(Checkout, announcements::Before)],
    records: &[(Checkout, Recorded)],
    pulled: &mut [Moved],
) {
    // A checkout left as it is has its HEAD as both ids: only the moved.
    for moved in pulled.iter_mut().filter(|moved| moved.moved()) {
        let Some((_, before)) = before
            .iter()
            .find(|(checkout, _)| *checkout == moved.checkout)
        else {
            continue;
        };
        let now = announcements::load(&announcements::own_file(moved.checkout, checkouts));
        let record = records
            .iter()
            .find(|(checkout, _)| *checkout == moved.checkout)
            .map(|(_, record)| record);
        // An unread new HEAD may have moved anywhere, and a kept record's
        // commit wasn't what `before` was read from: pointed to always.
        let changed = match (before, now) {
            _ if moved.new.is_none() => true,
            _ if matches!(record, Some(Recorded::Kept(_))) => true,
            (Ok(before), Ok(now)) => *before != now,
            _ => true,
        };
        if changed {
            // The record's commit when it was compared from or kept
            // (decision 54): what the next update compares from too.
            let since = record
                .and_then(Recorded::since)
                .unwrap_or(&moved.old)
                .to_owned();
            tracing::warn!(
                repo = moved.checkout.name(),
                text = %format!(
                    "{}; to see them: {}",
                    moved::UNCOMPARED,
                    moved::preview_since(moved.checkout, &since)
                ),
                "announcements not compared"
            );
            moved.uncompared = Some(since);
        }
    }
}

/// The migrations the new announcements `shown` name (ops spec,
/// "Migrations"; sb-go's `PromptForMigrations` and `ExecuteMigrations`),
/// all or none: `--migrations`, or else [`MIGRATIONS_QUESTION`]
/// (`confirm`, on the alternate screen with their table as its context,
/// `steps` paused over it; default no). Their table goes to stdout too
/// when stdout isn't the tree's terminal. The decision is a notice under
/// the run's newest step (decision 39): `Migrations run: <repo> <tag>,
/// ...`, or the warning `Skipped migrations: ...` (decision 22). Run:
/// `steps` paused below, `Starting migration execution`, then for each
/// `Running migration '<tag>' for <Repo> repository` and ansible's run of
/// that tag in that checkout's playbook, attached, its lines on stdout as
/// `sb install`'s, then `All migrations completed successfully`. sb's
/// lines go to `lines`, a stream that strips colour when it is off
/// (anstream's); the run log gets the decision and each migration.
///
/// # Errors
///
/// The question unanswered (its own error, after the warning notice
/// `Migrations interrupted; to run by hand: ...` naming every one); a
/// migration that fails (`failed to execute
/// migration '<tag>' for <Repo> repository (to run by hand: ...): ...`,
/// exit 1, it and the ones after it named as the lines that run them by
/// hand), or is interrupted (the same lines in a warning, then exec's
/// quiet exit, sb ending by the signal); `lines` that can't be written.
async fn migrations(
    update: &Update<'_>,
    shown: &[(Checkout, Vec<Announcement>)],
    confirm: impl FnOnce(&str, &str) -> Result<bool, PromptError>,
    settled: impl FnOnce(&mut Runner),
    steps: &mut Runner,
    shutdown: &Shutdown,
    lines: &mut impl Write,
) -> anyhow::Result<()> {
    let pending = announcements::migrations(shown);
    if pending.is_empty() {
        settled(steps);
        return Ok(());
    }
    // On stdout as before when it is a pipe or a file; on its terminal the
    // tree is live, so the table is the question's context only.
    if !update.stdout_terminal {
        steps.pause_below();
        announcements::show_migrations(&pending)?;
    }
    let approved = match update.args.migrations {
        Some(Migrations::Run) => true,
        Some(Migrations::Skip) => false,
        None => {
            steps.pause_over();
            let colour = sb_term_ui::colour_on(sb_term_ui::Stream::Stderr);
            let context = announcements::migrations_table(&pending, colour, None);
            match confirm(MIGRATIONS_QUESTION, &context) {
                Ok(approved) => approved,
                // No answer (Ctrl-C, a hangup, no terminal mid-question):
                // the alternate screen took the table with it, so they
                // are named first, as after the viewer (difference 43),
                // with the next update that offers them again (the
                // records are kept, decision 54); the question's own
                // error ends the run as before.
                Err(err) => {
                    warn_interrupted(steps, &pending);
                    return Err(err.into());
                }
            }
        }
    };
    settled(steps);
    let named = named(&pending);
    // The run log keeps what was decided and what ran (decision 22), as
    // the runner's notices reach it; these lines aren't a runner's, since
    // the playbooks run attached.
    tracing::info!(
        migrations = %named,
        approved,
        by_flag = update.args.migrations.is_some(),
        "migrations decided"
    );
    if !approved {
        tracing::warn!(migrations = %named, "migrations skipped");
        steps.warn(format!("Skipped migrations: {named}"));
        return Ok(());
    }
    steps.info(format!("Migrations run: {named}"));
    // The playbooks are attached and write on the normal screen: the live
    // tree is drawn again below them.
    steps.pause_below();
    run_pending(&pending, update.checkouts, update.ansible, shutdown, lines).await
}

/// `pending`'s names as the warnings and the run log give them: `<Repo>
/// <tag>`, `, `-joined.
fn named(pending: &[Pending]) -> String {
    pending
        .iter()
        .map(|migration| format!("{} {}", migration.repo.name(), migration.tag))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `text` as one of sb's lines on `lines`, flushed.
///
/// # Errors
///
/// cli-core's `OutputError` when `lines` can't be written.
pub(crate) fn write_line(lines: &mut dyn Write, text: &str) -> anyhow::Result<()> {
    writeln!(lines, "{text}")
        .and_then(|()| lines.flush())
        .map_err(exit::output_error)?;
    Ok(())
}

/// The migrations not run, declined or skipped by the flag: the warning
/// `Skipped migrations: <repo> <tag>, ...` (decision 22), and the run
/// log's record of them.
///
/// # Errors
///
/// `lines` that can't be written.
pub(crate) fn warn_skipped(lines: &mut dyn Write, pending: &[Pending]) -> anyhow::Result<()> {
    let named = named(pending);
    tracing::warn!(migrations = %named, "migrations skipped");
    // sb's `warning:` line, as the binary's own: the theme's warn colour,
    // which `lines` (anstream's stderr in sb) strips when colour is off.
    let style = theme::current().style(theme::Role::Warn);
    write_line(
        lines,
        &format!(
            "{style}warning:{style:#} {}",
            exit::escaped(&format!("Skipped migrations: {named}"))
        ),
    )
}

/// The migrations `pending`, run (ops spec, "Migrations"; sb-go's
/// `ExecuteMigrations`): `Starting migration execution`, then for each
/// `Running migration '<tag>' for <Repo> repository` and ansible's run of
/// that tag in that checkout's playbook under the Saltbox root `root`,
/// attached, its lines on stdout as `sb install`'s, then `All migrations
/// completed successfully`. `update`'s and `announcements preview`'s.
///
/// # Errors
///
/// A migration that fails (`failed to execute migration '<tag>' for
/// <Repo> repository (to run by hand: ...): ...`, exit 1, it and the ones
/// after it named as the lines that run them by hand), or is interrupted
/// (the same lines in a warning, then exec's quiet exit, sb ending by the
/// signal); `lines` that can't be written.
pub(crate) async fn run_pending(
    pending: &[Pending],
    checkouts: &Checkouts,
    ansible: &Ansible,
    shutdown: &Shutdown,
    lines: &mut impl Write,
) -> anyhow::Result<()> {
    let write = write_line;
    write(lines, "Starting migration execution")?;
    for (at, migration) in pending.iter().enumerate() {
        let name = migration.repo.name();
        let tag = &migration.tag;
        tracing::info!(repo = name, tag = %tag, "migration started");
        write(
            lines,
            &exit::escaped(&format!("Running migration '{tag}' for {name} repository")),
        )?;
        let tags = [tag.clone()];
        // A failure or an interrupt names this migration and those after
        // it, which the next update won't offer again (the announcements
        // are no longer new): each as the line that runs it by hand
        // (difference 43).
        let left = || by_hand(&pending[at..]);
        // In parentheses, so the cause shown after it isn't read as the
        // last line's.
        let context = || {
            format!(
                "failed to execute migration '{tag}' for {name} repository (to run by hand: {})",
                left()
            )
        };
        // ansible's lines on stdout, as `sb install`'s.
        let ran = ansible
            .run(
                &checkouts.playbooks(migration.repo),
                Tags::Given(&tags),
                &RunArgs::default(),
                shutdown,
                &mut sb_cli_core::tail::Tracked::stdout(io::stdout()),
            )
            .await
            .with_context(context)?;
        // An interrupted run (exec's `attached`: sb's SIGTERM or hangup, a
        // Ctrl-C before the child started or one it died of): the
        // warning, then exec's quiet exit (its `pass_through`), cli-core
        // ending sb by the signal. Ansible itself takes Ctrl-C and exits
        // 99 (ansible spec, assumption 5): the failure below, its list
        // the same.
        if ran.outcome.ending == Ending::Interrupted {
            warn_unrun(lines, &left())?;
            return Err(Exit(1).into());
        }
        // It ran: Ansible's output above says why, so no log pointer
        // (the maintainer, 2026-11-18). A playbook that couldn't start
        // keeps it (the `?` on `run` above).
        let _ran = ran
            .check()
            .map_err(exit::no_pointer)
            .with_context(context)?;
        tracing::info!(repo = name, tag = %tag, "migration completed");
    }
    write(lines, "All migrations completed successfully")
}

/// After the viewer: closed (`q`, Esc), the run goes on. Left by Ctrl-C
/// or a signal, the run ends there, its pending migrations named first
/// as an interrupted migration names them (`Migrations interrupted; to
/// run by hand: ..., or run sb update again, which offers them`,
/// decision 22, difference 43 and decision 54: the records are kept),
/// in a warning notice of `steps`' tree:
/// Ctrl-C with 130, as the viewer's other callers, a signal with the
/// quiet exit cli-core ends by. A viewer that failed (its screen
/// couldn't be set up, drawn or read) names them the same way, then
/// ends the run with its error.
///
/// # Errors
///
/// The ending, or the viewer's error.
fn left_viewer(
    ending: anyhow::Result<sb_tui::Ending>,
    shown: &[(Checkout, Vec<Announcement>)],
    steps: &mut Runner,
) -> anyhow::Result<()> {
    if matches!(ending, Ok(sb_tui::Ending::Quit)) {
        return Ok(());
    }
    let pending = announcements::migrations(shown);
    if !pending.is_empty() {
        warn_interrupted(steps, &pending);
    }
    let code = match ending? {
        sb_tui::Ending::Interrupted => 130,
        _ => 1,
    };
    Err(Exit(code).into())
}

/// `pending`, none of them run, named in the warning notice
/// `Migrations interrupted; to run by hand: ..., or run sb update again,
/// which offers them` of `steps`' tree (the comparison records are kept
/// then, decision 54),
/// printed at the run's end (decision 39), and in the run log: after the
/// viewer was left by Ctrl-C or a signal or failed, or the migrations
/// question was left without an answer.
fn warn_interrupted(steps: &mut Runner, pending: &[Pending]) {
    let unrun = by_hand(pending);
    tracing::warn!(migrations = %unrun, "migrations interrupted");
    steps.warn(format!(
        "Migrations interrupted; to run by hand: {unrun}, or run sb update again, which \
         offers them"
    ));
}

/// The warning naming the migrations not run, `unrun` (the `sb install`
/// lines), and the run log's record of them.
///
/// # Errors
///
/// `lines` that can't be written.
fn warn_unrun(lines: &mut dyn Write, unrun: &str) -> anyhow::Result<()> {
    tracing::warn!(migrations = %unrun, "migrations interrupted");
    let style = theme::current().style(theme::Role::Warn);
    writeln!(
        lines,
        "{style}warning:{style:#} {}",
        exit::escaped(&format!("Migrations interrupted; to run by hand: {unrun}"))
    )
    .and_then(|()| lines.flush())
    .map_err(exit::output_error)?;
    Ok(())
}

/// The migrations `left` as the `sb install` lines that run them by
/// hand, `, `-joined: Saltbox's tag as it is, Sandbox's with its
/// `sandbox-` prefix, as `sb install` routes tags (ansible spec).
pub(crate) fn by_hand(left: &[Pending]) -> String {
    let lines: Vec<String> = left
        .iter()
        .map(|migration| match migration.repo {
            Checkout::Saltbox => format!("sb install {}", migration.tag),
            Checkout::Sandbox => format!("sb install sandbox-{}", migration.tag),
        })
        .collect();
    lines.join(", ")
}

/// The flags that answer update's questions.
#[derive(Debug, Clone, Copy)]
struct Answers {
    branch: Option<Answer>,
    discard_local: bool,
    skip_git: bool,
}

/// What a checkout's step does with its git, decided before any step.
#[derive(Debug)]
struct Planned {
    /// The notices for its step: the branch's, then the local changes';
    /// for a checkout left as it is, only the latter; then where its
    /// announcements are compared from, when its record says.
    notices: Vec<String>,
    /// The warnings for its step: a comparison record that couldn't be
    /// read or used.
    warnings: Vec<String>,
    /// Its git steps.
    git: Git,
    /// Its update discards local changes (its local changes question
    /// accepted, or `--discard-local`, with something to discard).
    discards: bool,
    /// Its comparison record was voided ([`Recorded::Voided`]): its git
    /// phase writes over it, removed or not ([`remember`]).
    voided: bool,
}

/// A checkout's git steps.
#[derive(Debug)]
enum Git {
    /// Fetched and reset to this branch.
    Update(String),
    /// Left as it is, and why, for the run log (`--skip-git`,
    /// `declined`).
    Left(&'static str),
}

/// The questions for an opened checkout: its branch ([`branch::resolve`])
/// and then its local changes ([`discard::decide`], decision 40), both
/// through `ask`; under `--skip-git` neither, the checkout left as it
/// is. The outer error ends the run before any step (an unanswered
/// question); the inner one is the checkout's that couldn't be opened or
/// read, kept for its own step. What the up-front check read (`read`)
/// is used for the branch it was read for, not read again.
///
/// # Errors
///
/// A question unanswered, or a refused branch name (`error updating
/// <Repo>: ...`).
async fn plan(
    opened: anyhow::Result<Opened>,
    read: Option<UpFront>,
    answers: Answers,
    mut ask: impl FnMut(&str, &str, &'static str) -> Result<bool, PromptError>,
    shutdown: &Shutdown,
) -> anyhow::Result<anyhow::Result<(Repo, Planned)>> {
    let opened = match opened {
        Ok(opened) => opened,
        Err(err) => return Ok(Err(err)),
    };
    if answers.skip_git {
        let planned = Planned {
            notices: Vec::new(),
            warnings: Vec::new(),
            git: Git::Left("--skip-git"),
            discards: false,
            voided: false,
        };
        return Ok(Ok((opened.repo, planned)));
    }
    let name = opened.repo.name().to_owned();
    let context = || format!("error updating {name}");
    let Resolved {
        branch,
        mut notices,
    } = branch::resolve(
        &opened.repo,
        &opened.current,
        DEFAULT_BRANCH,
        answers.branch,
        |shown: &str, question: &str| ask(shown, question, BRANCH_FLAGS),
        shutdown,
    )
    .await
    .with_context(context)?;
    let doing = format!("updating to '{branch}'");
    let decided = match read {
        Some(read) if read.branch == branch => discard::decide_on(
            &opened.repo,
            &read.discards,
            answers.discard_local,
            purpose(&doing),
            ask,
        ),
        _ => {
            discard::decide(
                &opened.repo,
                &opened.current,
                &branch,
                answers.discard_local,
                purpose(&doing),
                ask,
                shutdown,
            )
            .await
        }
    };
    let Decision {
        update,
        discards,
        notice,
    } = match decided {
        Ok(decision) => decision,
        // git couldn't read the checkout: its own step fails on it.
        Err(err) if err.downcast_ref::<sb_repo::RepoError>().is_some() => {
            return Ok(Err(err));
        }
        Err(err) => return Err(err.context(context())),
    };
    // Left as it is, the branch's notice (a reset, the current branch
    // updated) would say what didn't happen: the answer alone is noted.
    let planned = if update {
        notices.extend(notice);
        Planned {
            notices,
            warnings: Vec::new(),
            git: Git::Update(branch),
            discards,
            voided: false,
        }
    } else {
        Planned {
            notices: notice.into_iter().collect(),
            warnings: Vec::new(),
            git: Git::Left("declined"),
            discards: false,
            voided: false,
        }
    };
    Ok(Ok((opened.repo, planned)))
}

/// The tags cache the tag steps rebuild, and what the checkouts' pulls
/// moved.
struct Cache<'a> {
    tags: &'a mut TagCache,
    pulled: &'a mut Vec<Moved>,
}

/// A checkout's tags rebuild, due once both checkouts' git steps have
/// ended (step 9a, decision 46).
#[derive(Debug)]
struct Due {
    checkout: Checkout,
    playbooks: sb_ansible::Repo,
    /// The HEAD its git phase read after the pull, which the entry
    /// records.
    head: String,
    /// Rebuilt always, compared with nothing: left as it is (decision
    /// 41), or its local changes discarded, whose old entry may hold the
    /// tags of local roles.
    rebuild_only: bool,
    /// The old entry, when valid for the commit before the pull
    /// (decision 37), read before any rebuild writes over it.
    before: Option<Vec<String>>,
    /// Its checkout's place in `pulled`.
    at: usize,
}

/// Step 9a (decision 46): "Updating Saltbox tags cache", then "Updating
/// Sandbox tags cache", each top-level step only when `dues` has it. With
/// both due on 2 or more physical cores (ansible's `listings_at_once`),
/// Sandbox's listing starts with Saltbox's (it stops with `shutdown`'s
/// token, the run's) and runs alongside Saltbox's step; Sandbox's step
/// waits for what is left of it. Each step runs whatever the other's
/// result, and what a rebuild lists is compared with the old entry.
///
/// # Errors
///
/// The first failed step's quiet `Exit`, Saltbox's before Sandbox's.
async fn tag_steps(
    runner: &mut Runner,
    cache: &mut Cache<'_>,
    ansible: &Ansible,
    shutdown: &Shutdown,
    [saltbox, sandbox]: [Option<Due>; 2],
) -> Result<(), Exit> {
    let mut started = match (&saltbox, &sandbox) {
        (Some(_), Some(due)) if ansible.listings_at_once() => Some(StartedListing::start(
            ansible,
            &due.playbooks,
            due.head.clone(),
            &shutdown.token(),
        )),
        _ => None,
    };
    let mut first = Ok(());
    if let Some(due) = &saltbox {
        let done = tag_step(runner, cache.tags, ansible, due, None, started.as_mut()).await;
        first = first.and(compared(cache, due, done));
    }
    if let Some(due) = &sandbox {
        let done = tag_step(runner, cache.tags, ansible, due, started.take(), None).await;
        first = first.and(compared(cache, due, done));
    }
    first
}

/// One tag step, "Updating <Repo> tags cache": `started` waited for
/// (Sandbox's, started at once), else `due`'s listing started under the
/// step; `beside` (the other listing) runs alongside it. A step that
/// doesn't start (after Ctrl-C) stops `started` and waits for it.
///
/// # Errors
///
/// The step's quiet `Exit`, its block shown.
async fn tag_step(
    runner: &mut Runner,
    tags: &mut TagCache,
    ansible: &Ansible,
    due: &Due,
    started: Option<StartedListing<'_>>,
    beside: Option<&mut StartedListing<'_>>,
) -> Result<Vec<String>, Exit> {
    let label = sb_ansible::cache_label(due.playbooks.kind());
    let mut waiting = started;
    let done = runner
        .step(Labels::new(label.clone(), label), async |step| {
            let token = step.token();
            let listing = waiting.take().unwrap_or_else(|| {
                StartedListing::start(ansible, &due.playbooks, due.head.clone(), &token)
            });
            let recorded = tags.record_started(listing);
            match beside {
                Some(other) => other.alongside(recorded).await,
                None => recorded.await,
            }
            .context("error running and caching ansible tags")
        })
        .await;
    if let Some(started) = waiting {
        started.stop().await;
    }
    done
}

/// A tag step's result: the new tags compared with `due`'s old entry, for
/// what moved (decision 37), when it had one and wasn't left as it is.
///
/// # Errors
///
/// The step's quiet `Exit`.
fn compared(cache: &mut Cache<'_>, due: &Due, done: Result<Vec<String>, Exit>) -> Result<(), Exit> {
    let after = done?;
    if due.rebuild_only {
        return Ok(());
    }
    let name = due.checkout.name();
    if let Some(before) = &due.before {
        let diff = TagDiff::between(due.checkout, before, &after);
        tracing::info!(
            repo = name,
            added = %diff.added.join(", "),
            removed = %diff.removed.join(", "),
            "tags compared"
        );
        cache.pulled[due.at].tags = Some(diff);
    } else {
        tracing::info!(
            repo = name,
            reason = "no valid cache entry for the old commit",
            "tags not compared"
        );
    }
    Ok(())
}

/// Step 7 (decision 46): "Updating Saltbox and Sandbox" (success
/// "Saltbox and Sandbox updated"): both checkouts' notices (Saltbox's
/// first), the Saltbox user from the Saltbox root's accounts.yml, each
/// checkout's git phase ([`git_phases`]: fetched and reset to its
/// resolved branch and owned by that user, at once where the host has
/// the cores, each pull recorded in `cache.pulled` and the run log), then
/// python-env's `reconcile_runtime` for Saltbox (deadsnakes, venv, fact,
/// as `update-venv`). What it hands on is each checkout's tags rebuild,
/// when the commit moved or the cache has no tags for the checkout, due
/// for step 9a ([`tag_steps`]), with the old entry when valid for the
/// HEAD before the pull (ansible's `fresh`), read now, before the rebuild
/// writes over it (ops spec, "What moved, and the closing hint"). A
/// checkout that couldn't be opened fails here with its error (sb-go's
/// `error updating <Repo>: inspect required directory ...`): Saltbox's
/// before anything runs, Sandbox's after Saltbox's git phase.
async fn checkouts_step(
    runner: &mut Runner,
    [saltbox, sandbox]: [anyhow::Result<(Repo, Planned)>; 2],
    update: &Update<'_>,
    cache: &mut Cache<'_>,
) -> Result<[Option<Due>; 2], Exit> {
    let labels = Labels::new(
        "Updating Saltbox and Sandbox",
        "Saltbox and Sandbox updated",
    )
    .failure("Saltbox and Sandbox update");
    runner
        .step(labels, async |step: &mut Step| {
            let saltbox = saltbox.context("error updating Saltbox")?;
            let planned = std::iter::once(&saltbox).chain(sandbox.as_ref().ok());
            for (_, planned) in planned {
                for notice in &planned.notices {
                    step.info(notice);
                }
                for warning in &planned.warnings {
                    step.warn(warning);
                }
            }
            let user = sb_config::user::saltbox_user(update.checkouts.root())
                .context("error getting saltbox user")?;
            // Before any git step can discard a checkout's local changes:
            // a run that left it as it is cached its local roles' tags
            // under its commit, and a failure anywhere after the discard
            // (the other checkout's phase included) mustn't leave that
            // entry valid for a retry at the same HEAD. A run that fails
            // before the discard lists it again next time, which costs
            // a listing only.
            let discarding = std::iter::once((Checkout::Saltbox, &saltbox.1)).chain(
                sandbox
                    .as_ref()
                    .ok()
                    .map(|(_, planned)| (Checkout::Sandbox, planned)),
            );
            for (checkout, _) in discarding.filter(|(_, planned)| planned.discards) {
                cache
                    .tags
                    .forget(&update.checkouts.playbooks(checkout))
                    .context("error dropping the tags cache's stale entry")?;
            }
            let [saltbox, sandbox] =
                git_phases(step, saltbox, sandbox, update, &user, cache).await?;
            // After the git phases, so the run that pulls Saltbox's
            // removal cleans too; under `--skip-git` as well (decision 53).
            hooks::clean_under(step, update.checkouts.path(Checkout::Saltbox));
            let dues = [
                due(cache, update.checkouts, saltbox),
                due(cache, update.checkouts, sandbox),
            ];
            reconcile_runtime(step, update.python, Some(&user)).await?;
            Ok(dues)
        })
        .await
}

/// What a checkout's git phase left: its HEAD before and after, whether
/// it was left as it is or its local changes discarded, and its place in
/// `pulled`.
#[derive(Debug)]
struct Phase {
    checkout: Checkout,
    old: String,
    new: String,
    left: bool,
    discarded: bool,
    at: usize,
}

/// Both checkouts' git phases under `step`, Saltbox's drawn first. With
/// both to update on 2 or more physical cores ([`Update::git_at_once`],
/// else host's `cores` rule) they run at once as term-ui's `group_all`
/// (each to its end: a failure doesn't stop the other's reset half-way),
/// both pulls recorded that finished, the first failure, Saltbox's
/// first, returned; otherwise in turn, a failure stopping before the
/// next. A checkout left as it is reads its branch and changes instead.
///
/// # Errors
///
/// Sandbox's checkout that couldn't be opened (after Saltbox's git
/// phase), git's reads, or a failed git phase's quiet `Exit`.
async fn git_phases(
    step: &mut Step,
    saltbox: (Repo, Planned),
    sandbox: anyhow::Result<(Repo, Planned)>,
    update: &Update<'_>,
    user: &str,
    cache: &mut Cache<'_>,
) -> anyhow::Result<[Phase; 2]> {
    if let Ok(sandbox) = &sandbox
        && let (Git::Update(saltbox_branch), Git::Update(sandbox_branch)) =
            (&saltbox.1.git, &sandbox.1.git)
        && git_at_once(update)
    {
        let olds = [
            old_head(&saltbox.0, step).await?,
            old_head(&sandbox.0, step).await?,
        ];
        let state = &update.python.layout.state;
        let wrote = [
            remember(step, state, Checkout::Saltbox, &olds[0], saltbox.1.voided),
            remember(step, state, Checkout::Sandbox, &olds[1], sandbox.1.voided),
        ];
        // Each sibling reads its HEAD after its own pull, so a pull that
        // finished is known (and recorded below) even when the other is
        // interrupted or fails afterwards (decision 38), as in turn.
        let mut group = step.group_all::<String>();
        for (repo, branch) in [(&saltbox.0, saltbox_branch), (&sandbox.0, sandbox_branch)] {
            let (repo, branch, user) = (repo.clone(), branch.clone(), user.to_owned());
            group.spawn(
                branch::repository_labels(repo.name(), &branch),
                async move |mut step| {
                    repo.fetch_and_reset(&branch, &user, &mut step).await?;
                    repo.head(&step.token())
                        .await
                        .context("error getting new commit hash")
                },
            );
        }
        let ended = group.join().await;
        // Every finished pull recorded before the first failure returns
        // (why not `collect::<Result<_, _>>`: it would stop at Saltbox's
        // failure, before Sandbox's finished pull).
        let checkouts = [
            (Checkout::Saltbox, &saltbox.1),
            (Checkout::Sandbox, &sandbox.1),
        ];
        let mut phases = Vec::new();
        let mut first = None;
        for ((((checkout, planned), repo), wrote), (old, ended)) in checkouts
            .into_iter()
            .zip([&saltbox.0, &sandbox.0])
            .zip(wrote)
            .zip(olds.into_iter().zip(ended))
        {
            match ended {
                Ok(new) => phases.push(pulled(cache, checkout, old, new, planned.discards)),
                Err(exit) => {
                    let wrote = wrote.then(|| since::path(state, checkout));
                    failed_pull(step, cache, checkout, repo, old, wrote).await;
                    first.get_or_insert(exit);
                }
            }
        }
        if let Some(exit) = first {
            return Err(exit.into());
        }
        let [saltbox, sandbox]: [Phase; 2] = phases
            .try_into()
            .expect("group_all gives one result for each of its two siblings");
        return Ok([saltbox, sandbox]);
    }
    let state = &update.python.layout.state;
    let saltbox = phase(step, Checkout::Saltbox, saltbox, user, state, cache).await?;
    let sandbox = sandbox.context("error updating Sandbox")?;
    let sandbox = phase(step, Checkout::Sandbox, sandbox, user, state, cache).await?;
    Ok([saltbox, sandbox])
}

/// Whether both checkouts' git phases run at once: [`Update::git_at_once`],
/// or one per physical core sb may run on (host's `cores`, the rule the
/// tag listings and python-env's probes take), noted in the run log.
fn git_at_once(update: &Update<'_>) -> bool {
    let cores = update
        .git_at_once
        .unwrap_or_else(sb_host::cores::children_at_once);
    let at_once = cores.get() >= 2;
    tracing::info!(cores, at_once, "git phases at once");
    at_once
}

/// One checkout's git phase in turn under `step`: its HEAD before, then
/// "Updating <Repo> repository" and its pull recorded, or, left as it is,
/// its branch and changes read.
///
/// # Errors
///
/// git's reads, or the repository step's quiet `Exit`.
async fn phase(
    step: &mut Step,
    checkout: Checkout,
    (repo, planned): (Repo, Planned),
    user: &str,
    state: &Path,
    cache: &mut Cache<'_>,
) -> anyhow::Result<Phase> {
    let old = old_head(&repo, step).await?;
    match &planned.git {
        Git::Update(branch) => {
            let wrote = remember(step, state, checkout, &old, planned.voided);
            let updated = async {
                branch::update(step, &repo, branch, user).await?;
                repo.head(&step.token())
                    .await
                    .context("error getting new commit hash")
            }
            .await;
            match updated {
                Ok(new) => Ok(pulled(cache, checkout, old, new, planned.discards)),
                Err(err) => {
                    let wrote = wrote.then(|| since::path(state, checkout));
                    failed_pull(step, cache, checkout, &repo, old, wrote).await;
                    Err(err)
                }
            }
        }
        Git::Left(reason) => {
            let left = left_as_is(&repo, reason, &old, step).await?;
            let at = cache.pulled.len();
            cache.pulled.push(Moved {
                checkout,
                old: old.clone(),
                new: Some(old.clone()),
                tags: None,
                left: Some(left),
                uncompared: None,
            });
            Ok(Phase {
                checkout,
                new: old.clone(),
                old,
                left: true,
                discarded: false,
                at,
            })
        }
    }
}

/// A checkout's HEAD before its git phase.
///
/// # Errors
///
/// The HEAD's read, as `error getting old commit hash`.
async fn old_head(repo: &Repo, step: &Step) -> anyhow::Result<String> {
    repo.head(&step.token())
        .await
        .context("error getting old commit hash")
}

/// A finished pull, its HEAD after it read right after the fetch and
/// reset (HEAD doesn't move in the runtime, and what moved is then known
/// if the runtime fails: decision 38), recorded in `cache.pulled` and the
/// run log; `discarded`, its local changes were discarded.
fn pulled(
    cache: &mut Cache<'_>,
    checkout: Checkout,
    old: String,
    new: String,
    discarded: bool,
) -> Phase {
    tracing::info!(repo = checkout.name(), old = %old, new = %new, "checkout pulled");
    let at = cache.pulled.len();
    cache.pulled.push(Moved {
        checkout,
        old: old.clone(),
        new: Some(new.clone()),
        tags: None,
        left: None,
        uncompared: None,
    });
    Phase {
        checkout,
        old,
        new,
        left: false,
        discarded,
        at,
    }
}

/// `checkout`'s comparison record (decision 54) before its git phase can
/// move it: `old`, its HEAD now, unless the record already holds a
/// commit, the oldest one not yet compared, which it keeps; a record
/// `voided` ([`Recorded::Voided`]) is written over, its removal having
/// failed or not. One that can't be written is a warning under `step`
/// naming it; the update goes on as without records. Whether this run
/// wrote it.
fn remember(step: &mut Step, state: &Path, checkout: Checkout, old: &str, voided: bool) -> bool {
    let (name, path) = (checkout.name(), since::path(state, checkout));
    if !voided && let Ok(Some(kept)) = since::read(&path) {
        tracing::info!(repo = name, since = %kept, "comparison record kept");
        return false;
    }
    match since::write(&path, old) {
        Ok(()) => {
            tracing::info!(repo = name, since = %old, "comparison record written");
            true
        }
        Err(err) => {
            tracing::warn!(repo = name, file = %path.display(), error = %err, "comparison record not written");
            step.warn(format!(
                "{name}: comparison record {} not written ({err}); if this run ends before \
                 the comparison, the next one won't offer these announcements",
                path.display()
            ));
            false
        }
    }
}

/// What a checkout's comparison record (decision 54) is to this run
/// ([`recorded_before`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Recorded {
    /// There is none, or it can't be read: the announcements are compared
    /// with the file before the pull, and the git phase records its HEAD
    /// (over a record that can't be read).
    None,
    /// Compared from: its commit.
    Used(String),
    /// Kept, not used: its check in git was stopped (cancelled, or past
    /// repo's read limit), git couldn't be run, or HEAD couldn't be read,
    /// none of which says anything about the record. The announcements
    /// are compared with the file before the pull; the record isn't
    /// removed when the question is answered, and a run that ends before
    /// the comparison points to its commit whatever the file says.
    Kept(String),
    /// Voided: its commit isn't in the checkout, isn't in the history of
    /// its HEAD before the pull, or git can't check it (a corrupt
    /// object). Removed, and written over by the git phase if it can be
    /// ([`remember`]).
    Voided,
}

impl Recorded {
    /// The commit a run that ends before the comparison names, when the
    /// record decides it: its own, compared from or kept.
    fn since(&self) -> Option<&str> {
        match self {
            Self::Used(commit) | Self::Kept(commit) => Some(commit),
            Self::None | Self::Voided => None,
        }
    }

    /// Whether the record goes once the question is answered: all but a
    /// kept one, whose commit wasn't compared.
    fn cleared(&self) -> bool {
        !matches!(self, Self::Kept(_))
    }
}

/// What `checkout`'s announcements are compared with when its comparison
/// record holds a commit (decision 54): that commit's `announcements.yml`
/// (repo's `file_at`), a notice in `planned` saying so
/// ([`Recorded::Used`]); a commit with no such file is none (every entry
/// new), with a notice. Otherwise `None`, the file before the pull, as
/// without a record: when there is no record, or it can't be read (a
/// warning in `planned` naming it); when its check in git was stopped,
/// git couldn't be run (repo's [`RepoError::may_answer_later`]) or HEAD
/// couldn't be read, the record kept for the next run
/// ([`Recorded::Kept`], a warning naming it and how to stop that); and
/// when the record's commit isn't in the checkout (pruned after an
/// upstream history rewrite, or a re-clone), isn't in the history of its
/// HEAD before the pull, where none would offer every old migration
/// again, or git fails otherwise (a corrupt object)
/// ([`Recorded::Voided`]): a warning, and the record is removed, so the
/// git phase records this run's HEAD in its place.
async fn recorded_before(
    repo: &Repo,
    state: &Path,
    checkout: Checkout,
    planned: &mut Planned,
    token: &CancellationToken,
) -> (Recorded, Option<announcements::Before>) {
    let (name, path) = (checkout.name(), since::path(state, checkout));
    let unread = |planned: &mut Planned, err: &dyn std::fmt::Display| {
        tracing::warn!(repo = name, file = %path.display(), error = %err, "comparison record not used");
        planned.warnings.push(format!(
            "{name}: comparison record {} not used ({err}); announcements compared with \
             the file before this pull",
            path.display()
        ));
    };
    let void = |planned: &mut Planned, why: &dyn std::fmt::Display| {
        tracing::warn!(repo = name, file = %path.display(), why = %why, "comparison record voided");
        planned.warnings.push(format!(
            "{name}: comparison record {} not used ({why}); announcements compared with the \
             file before this pull, and this run's commit recorded in its place",
            path.display()
        ));
        planned.warnings.extend(since::removed_then(
            checkout,
            &path,
            "this run's commit is written over it if it can be",
        ));
        (Recorded::Voided, None)
    };
    // A failure that says nothing about the record keeps it: git gave no
    // answer (stopped, or not run), or HEAD couldn't be read.
    let kept = |planned: &mut Planned, err: RepoError, commit: String| {
        tracing::warn!(repo = name, file = %path.display(), error = %err, "comparison record kept, not used");
        planned.warnings.push(format!(
            "{name}: comparison record {} not used ({err}); announcements compared with \
             the file before this pull, and the record kept for the next update (remove it to \
             stop this warning and the re-offer)",
            path.display()
        ));
        (Recorded::Kept(commit), None)
    };
    // git's own refusal voids it.
    let failed = |planned: &mut Planned, err: RepoError, commit: String| {
        if err.may_answer_later() {
            kept(planned, err, commit)
        } else {
            void(planned, &err)
        }
    };
    let commit = match since::read(&path) {
        Ok(Some(commit)) => commit,
        Ok(None) => return (Recorded::None, None),
        Err(err) => {
            unread(planned, &err);
            return (Recorded::None, None);
        }
    };
    let short = moved::short(&commit);
    let file = announcements::FILE;
    let read = match repo.file_at(&commit, file, token).await {
        Err(RepoError::Ref { .. }) => {
            return void(planned, &format!("{short} isn't a commit in the checkout"));
        }
        Err(RepoError::Blob(err)) => Err(announcements::LoadError::Read(err)),
        Err(err) => return failed(planned, err, commit),
        Ok(read) => Ok(read),
    };
    let head = match repo.head(token).await {
        Ok(head) => head,
        Err(err) => return kept(planned, err, commit),
    };
    match repo.is_ancestor(&commit, &head, token).await {
        Ok(true) => {}
        Ok(false) => {
            let why = format!("{short} isn't in the history of {}", moved::short(&head));
            return void(planned, &why);
        }
        Err(err) => return failed(planned, err, commit),
    }
    tracing::info!(repo = name, since = %commit, "announcements compared since a recorded commit");
    let text = match read {
        Ok(Some(text)) => text,
        Ok(None) => {
            planned.notices.push(format!(
                "{name}: announcements compared since {short}, which has no {file}: every \
                 announcement is new"
            ));
            return (Recorded::Used(commit), Some(Ok(None)));
        }
        Err(err) => return (Recorded::Used(commit), Some(Err(err))),
    };
    planned.notices.push(format!(
        "{name}: announcements compared since {short}, where an earlier update ended before \
         comparing them"
    ));
    let parsed = announcements::parse_file(&format!("{short}:{file}"), &text)
        .map(Some)
        .map_err(|issues| announcements::LoadError::Parse(announcements::joined(&issues)));
    (Recorded::Used(commit), Some(parsed))
}

/// The comparison records of the updated checkouts (`records`) removed
/// (decision 54), but kept ones ([`Recorded::cleared`]), once their
/// comparison returned and its migrations question was answered or not
/// needed. One that can't be removed is a warning under `steps`' newest
/// step naming it: the next update compares since it again.
fn clear_records(steps: &mut Runner, state: &Path, records: &[(Checkout, Recorded)]) {
    let cleared = records.iter().filter(|(_, record)| record.cleared());
    for (checkout, _) in cleared {
        if let Some(warning) = since::removed(*checkout, &since::path(state, *checkout)) {
            steps.warn(warning);
        }
    }
}

/// `checkout`'s record at `path` removed, a warning under `step` when it
/// can't be.
fn clear_record(step: &mut Step, checkout: Checkout, path: &Path) {
    if let Some(warning) = since::removed(checkout, path) {
        step.warn(warning);
    }
}

/// A checkout whose git phase failed (ops spec, "What moved, and the
/// closing hint"): its HEAD read again, since a later sub-step of the
/// same phase (the submodule update, the ownership) can fail after the
/// reset moved it. Moved, it is recorded as a finished pull, so a run
/// that ends before the comparison points to its announcements; not
/// moved, nothing is recorded, as before, and the comparison record this
/// run wrote for it (`wrote`, none being there before) is removed, so a
/// failed fetch leaves none (decision 54; one that can't be removed is a
/// warning under `step`). A HEAD that can't be read is recorded with no
/// new id ([`Moved::new`]): it may have moved, so it gets the pointer
/// whatever its announcements file says. The read has a token of its
/// own, local and within repo's 10 s: after Ctrl-C the run's token is
/// cancelled, and the phase's git has stopped.
async fn failed_pull(
    step: &mut Step,
    cache: &mut Cache<'_>,
    checkout: Checkout,
    repo: &Repo,
    old: String,
    wrote: Option<PathBuf>,
) {
    match repo.head(&CancellationToken::new()).await {
        Ok(new) if new == old => {
            if let Some(path) = wrote {
                clear_record(step, checkout, &path);
            }
        }
        Ok(new) => {
            let _ = pulled(cache, checkout, old, new, false);
        }
        Err(err) => {
            tracing::warn!(
                repo = checkout.name(),
                old = %old,
                error = %err,
                "new commit unreadable after a failed git phase"
            );
            cache.pulled.push(Moved {
                checkout,
                old,
                new: None,
                tags: None,
                left: None,
                uncompared: None,
            });
        }
    }
}

/// A checkout's tags rebuild after its git phase, if one is due: sb-go's
/// rule for update (ops spec, step 9a), rebuilt when the commit moved or
/// no tags are cached. Why not `TagCache::tags`, which also rebuilds an
/// entry cached at another commit: that isn't sb-go's update rule. A
/// checkout left as it is is rebuilt always (decision 41): its HEAD can't
/// move, and its roles may have changed by hand; no tags are compared
/// then. So is one whose local changes were discarded, moved or not: a
/// run that left it as it is cached its local roles' tags under its
/// commit, so its entry was dropped from the file before its git phase
/// ([`checkouts_step`]) and it is compared with nothing (its local tags
/// aren't shown as removed by the pull). Otherwise the old entry only
/// when valid for the commit before the pull (decision 37), read before
/// the rebuild writes over it.
fn due(cache: &Cache<'_>, checkouts: &Checkouts, phase: Phase) -> Option<Due> {
    let playbooks = checkouts.playbooks(phase.checkout);
    let rebuild_only = phase.left || phase.discarded;
    let cached = cache
        .tags
        .entry(&playbooks)
        .is_some_and(|entry| !entry.tags.is_empty());
    if !rebuild_only && phase.old == phase.new && cached {
        return None;
    }
    let before = (!rebuild_only)
        .then(|| cache.tags.fresh(&playbooks, &phase.old))
        .flatten();
    Some(Due {
        checkout: phase.checkout,
        playbooks,
        head: phase.new,
        rebuild_only,
        before,
        at: phase.at,
    })
}

/// A checkout left as it is, for what moved (decisions 40 and 41): its
/// branch and working-tree changes, read under `step`, and the run log's
/// `git skipped` with `reason` and its HEAD, `old`.
///
/// # Errors
///
/// git's reads, as `error reading <Repo>'s branch` or `... local
/// changes`.
async fn left_as_is(repo: &Repo, reason: &str, old: &str, step: &Step) -> anyhow::Result<Left> {
    let (name, token) = (repo.name(), &step.token());
    let branch = repo
        .current_branch(token)
        .await
        .with_context(|| format!("error reading {name}'s branch"))?;
    let changes = repo
        .local_changes(token)
        .await
        .with_context(|| format!("error reading {name}'s local changes"))?
        .count();
    tracing::info!(
        repo = name,
        reason,
        head = %old,
        branch = %branch,
        changes,
        "git skipped"
    );
    Ok(Left { branch, changes })
}

/// "Securing Saltbox configuration permissions" (success "Saltbox
/// configuration permissions secured"): ops' `secure_existing_configs`,
/// sb-go's step after Saltbox's.
async fn secure_step(runner: &mut Runner, root: &Path) -> Result<(), Exit> {
    let labels = Labels::new(
        "Securing Saltbox configuration permissions",
        "Saltbox configuration permissions secured",
    )
    .failure("Saltbox configuration permission migration");
    runner
        .step(labels, async |step| {
            let skipped = configs::secure_existing_configs(root)
                .context("error securing Saltbox configuration permissions")?;
            for warning in skipped {
                step.warn(warning);
            }
            Ok(())
        })
        .await
}

#[cfg(test)]
mod tests {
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
}
