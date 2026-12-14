//! `sb announcements` (ops spec, "`sb announcements`"): Saltbox's and
//! Sandbox's announcements, read on sb's current-thread runtime; its
//! hidden `preview` and `check` (decisions 34 and 35), and `resolve`
//! (the announcement-conditions spec, D18).

use std::io::{IsTerminal as _, Write as _};
use std::path::Path;

use sb_cli_core::cancel::Shutdown;
use sb_cli_core::log::RunLog;

/// `sb announcements`. The runtime is built here, after parsing, as for
/// the other commands; the Saltbox root is `SB_SALTBOX_DIR`'s (ops
/// assumption 5).
///
/// # Errors
///
/// sb-ops' command's: a failed write, the viewer's.
pub fn announcements(shutdown: &Shutdown, log: Option<&RunLog>) -> anyhow::Result<()> {
    let checkouts = super::checkouts();
    super::block_on(sb_ops::announcements::announcements(
        &checkouts, shutdown, log,
    ))?
}

/// `sb announcements preview`: sb-ops' preview at `since`, `repo` alone if
/// given, the migrations run with `run_migrations`; `update`'s question
/// on the terminal, its runner and `ansible-playbook`.
///
/// # Errors
///
/// sb-ops' preview's.
pub fn preview(
    since: &str,
    repo: Option<sb_ops::Checkout>,
    run_migrations: bool,
    shutdown: &Shutdown,
    log: Option<&RunLog>,
) -> anyhow::Result<()> {
    let checkouts = super::checkouts();
    let ansible = super::ansible::ansible();
    let state = sb_python_env::Layout::for_sb().state;
    let preview = sb_ops::announcements::preview::Preview {
        checkouts: &checkouts,
        since,
        repo,
        run_migrations,
        ansible: &ansible,
        stdout_terminal: std::io::stdout().is_terminal(),
        // update's comparison records (a test's tree under the `testing`
        // feature).
        state: &state,
    };
    // A second signal SIGKILLs a migration's playbook still running, as
    // `sb update` registers it (exec decision 12).
    let _children = sb_exec::on_forced_exit(shutdown);
    let confirm =
        |question: &str| sb_term_ui::confirm(question, None, "--run-migrations", shutdown);
    let runner = || {
        sb_term_ui::Runner::start(
            "sb announcements preview",
            shutdown,
            log,
            sb_term_ui::Options::default(),
        )
    };
    super::block_on(sb_ops::announcements::preview::preview(
        &preview,
        sb_term_ui::can_ask(),
        confirm,
        runner,
        shutdown,
        &mut crate::stderr(),
    ))?
}

/// `sb announcements check`: sb-ops' check of `file`, or both checkouts'
/// own files, its lines on stdout.
///
/// # Errors
///
/// sb-ops' check's: its problems counted, no file, a failed write.
pub fn check(
    file: Option<&Path>,
    repo: Option<sb_ops::Checkout>,
    shutdown: &Shutdown,
) -> anyhow::Result<()> {
    let checkouts = super::checkouts();
    let check = sb_ops::announcements::check::Check {
        checkouts: &checkouts,
        file,
        repo,
    };
    super::block_on(sb_ops::announcements::check::check(
        &check,
        shutdown,
        &mut sb_cli_core::tail::Tracked::stdout(std::io::stdout().lock()),
    ))?
}

/// `sb announcements resolve`: sb-ops' answers for `roles` as `repo`'s
/// entries see them, on stdout: the JSON document, or the `appdata` line
/// and the table.
///
/// # Errors
///
/// sb-ops' resolve's fatal error, with stdout empty; a failed write.
pub fn resolve(roles: &[String], repo: sb_ops::Checkout, json: bool) -> anyhow::Result<()> {
    let checkouts = super::checkouts();
    let answers =
        sb_ops::announcements::resolve::resolve(&sb_ops::announcements::resolve::Resolve {
            checkouts: &checkouts,
            roles,
            repo,
        })?;
    let mut stdout = sb_cli_core::tail::Tracked::stdout(std::io::stdout().lock());
    if json {
        stdout
            .write_all(answers.json().as_bytes())
            .and_then(|()| stdout.flush())
            .map_err(sb_cli_core::exit::output_error)?;
        return Ok(());
    }
    writeln!(stdout, "{}", answers.appdata_line()).map_err(sb_cli_core::exit::output_error)?;
    drop(stdout);
    answers.table().print()?;
    Ok(())
}
