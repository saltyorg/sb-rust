//! The git child (repo spec, "Remote operations" and decision 4): the
//! host's git in the checkout, with exec's environment rules
//! (`GIT_TERMINAL_PROMPT=0`, ssh's failing askpass) plus `LC_ALL=C`, so
//! git's messages are the same in every locale.

use std::time::Duration;

use sb_cli_core::config::MAX_FILE_BYTES;
use sb_exec::{Captured, Cmd, Ending};
use sb_host::child_failure as failure;
use sb_term_ui::Step;
use tokio_util::sync::CancellationToken;

use crate::{Repo, RepoError};

/// `git rev-parse --is-inside-work-tree --show-prefix` at a working
/// tree's top: `true`, then the empty prefix's line, and nothing after
/// ([`Repo::require_root`]).
const ROOT_ANSWER: &str = "true\n\n";

/// A local read's limit.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// `ran` checked, its failure `wrap`ped around git's words, and that
/// inside [`RepoError::Stopped`] when the read was stopped before git
/// answered (its token cancelled, or past [`READ_TIMEOUT`]).
fn checked(ran: Captured, wrap: impl FnOnce(String) -> RepoError) -> Result<Captured, RepoError> {
    let stopped = matches!(ran.outcome.ending, Ending::Interrupted | Ending::TimedOut);
    ran.check().map_err(|failed| {
        let err = wrap(failure(&failed));
        if stopped {
            RepoError::Stopped(Box::new(err))
        } else {
            err
        }
    })
}

impl Repo {
    /// `git` in the checkout, with `LC_ALL=C`, and without the variables
    /// that point git at a repository, a working tree, an object store or
    /// an index other than the one it discovers from the checkout, or
    /// make it trace (sb-exec's [`Cmd::without_git_overrides`]), so an
    /// inherited one can't send a command, or [`Repo::require_root`]'s
    /// check, to another repository.
    pub(crate) fn git(&self) -> Cmd {
        Cmd::new(self.git.as_os_str())
            .cwd(&self.path)
            .env("LC_ALL", "C")
            .without_git_overrides()
    }

    /// `cmd`, a local read, captured within 10 s.
    ///
    /// # Errors
    ///
    /// [`RepoError::Git`] inside [`RepoError::NotRun`] when git can't be
    /// run.
    pub(crate) async fn read(
        &self,
        cmd: Cmd,
        token: &CancellationToken,
    ) -> Result<Captured, RepoError> {
        cmd.timeout(READ_TIMEOUT)
            .capture(token)
            .await
            .map_err(|err| {
                RepoError::NotRun(Box::new(RepoError::Git(format!("{err}: {}", err.cause()))))
            })
    }

    /// `cmd`, a change, streamed into `step` with no timeout: Ctrl-C and
    /// SIGTERM stop it through exec's process group (exec spec, `stream`).
    ///
    /// # Errors
    ///
    /// exec's spawn error or [`Failed`] (the command and its exit; the
    /// step shows git's last lines).
    pub(crate) async fn change(&self, step: &mut Step, cmd: Cmd) -> anyhow::Result<()> {
        // The output is in the step and the run log already.
        let _streamed = cmd.stream(step).await?.check()?;
        Ok(())
    }

    /// The current branch: `git rev-parse --abbrev-ref HEAD`, `HEAD` when
    /// detached (sb-go's git/git.go:89-97).
    ///
    /// # Errors
    ///
    /// [`RepoError::CurrentBranch`] with git's failure, inside
    /// [`RepoError::NotRun`] when git can't be run.
    pub async fn current_branch(&self, token: &CancellationToken) -> Result<String, RepoError> {
        let cmd = self.git().arg("rev-parse").arg("--abbrev-ref").arg("HEAD");
        let ran = self
            .read(cmd, token)
            .await
            .map_err(|err| err.rewrapped(RepoError::CurrentBranch))?;
        let ran = ran
            .check()
            .map_err(|failed| RepoError::CurrentBranch(failure(&failed)))?;
        Ok(ran.stdout.trim().to_string())
    }

    /// Refuse a path git doesn't see as the top directory of a working
    /// tree (repo spec, `require_root`), before anything reads or writes
    /// the checkout's changes: `git rev-parse --is-inside-work-tree
    /// --show-prefix` must print exactly `true` and an empty prefix, each
    /// on its line, with nothing after
    /// (<https://git-scm.com/docs/git-rev-parse#Documentation/git-rev-parse.txt---show-prefix>).
    /// git starts in the path and discovers the repository as every other
    /// command here does, so a directory inside another checkout gets its
    /// prefix there (`nested/`), and a bare repository or a `.git`
    /// directory `false`. A linked worktree, whose `.git` is a file, and a
    /// symlink to a checkout's top pass. Why not compare `--show-toplevel`
    /// with the path: git prints the top with symlinks resolved, so the
    /// path would need resolving the same way; the empty prefix is git's
    /// own answer. Why not `GIT_CEILING_DIRECTORIES`: it stops discovery
    /// above the path but lets a bare repository through.
    ///
    /// # Errors
    ///
    /// [`RepoError::NotCheckoutRoot`] as above; [`RepoError::Git`] when git
    /// fails (no repository there at all), inside [`RepoError::NotRun`]
    /// when it can't be run.
    pub(crate) async fn require_root(&self, token: &CancellationToken) -> Result<(), RepoError> {
        let cmd = self
            .git()
            .arg("rev-parse")
            .arg("--is-inside-work-tree")
            .arg("--show-prefix");
        let ran = self.read(cmd, token).await?;
        let ran = ran
            .check()
            .map_err(|failed| RepoError::Git(failure(&failed)))?;
        // The whole answer, not its lines: a prefix is printed as it is,
        // so a directory named with a leading line feed starts it with an
        // empty line.
        let reason = if ran.stdout == ROOT_ANSWER {
            return Ok(());
        } else if let Some(prefix) = ran.stdout.strip_prefix("true\n") {
            let prefix = prefix.strip_suffix('\n').unwrap_or(prefix);
            format!(
                "git found it inside another checkout, as '{}'",
                prefix.escape_debug()
            )
        } else if ran.stdout.starts_with("false\n") {
            "git found a repository without a working tree there".to_owned()
        } else {
            return Err(RepoError::Git(format!(
                "git rev-parse --is-inside-work-tree --show-prefix printed {:?}",
                ran.stdout
            )));
        };
        Err(RepoError::NotCheckoutRoot {
            repo: self.name.clone(),
            path: self.path.clone(),
            reason,
        })
    }

    /// Whether HEAD names no commit yet: an unborn branch, as `git init`
    /// leaves it before the first commit or checkout (`git rev-parse
    /// --verify --quiet HEAD` exits 1).
    ///
    /// # Errors
    ///
    /// [`RepoError::Git`] when git fails otherwise (no repository), inside
    /// [`RepoError::NotRun`] when it can't be run.
    pub async fn unborn(&self, token: &CancellationToken) -> Result<bool, RepoError> {
        Ok(!self.resolves("HEAD".to_owned(), token).await?)
    }

    /// The checked-out commit: `git rev-parse HEAD`, captured within 10 s
    /// (repo spec, `head()`). Callers compare it before and after an
    /// update.
    ///
    /// # Errors
    ///
    /// [`RepoError::Head`] with git's failure: an unborn branch, no
    /// repository, or no git; inside [`RepoError::Stopped`] for a
    /// cancelled or timed-out read and [`RepoError::NotRun`] when git
    /// can't be run.
    pub async fn head(&self, token: &CancellationToken) -> Result<String, RepoError> {
        let cmd = self.git().arg("rev-parse").arg("HEAD");
        let ran = self
            .read(cmd, token)
            .await
            .map_err(|err| err.rewrapped(RepoError::Head))?;
        let ran = checked(ran, RepoError::Head)?;
        Ok(ran.stdout.trim().to_string())
    }

    /// The text of the file at `path` (relative to the checkout's top) in
    /// the commit `reference` names (repo spec, amended 2026-11-18 for
    /// ops' `announcements preview`): `git rev-parse --verify --quiet
    /// <ref>^{commit}` (why not `--end-of-options`: a ref starting with `-`
    /// is refused first, as branch names are, repo decision 3), then `git
    /// ls-tree -l` for the path (a blob and its size, or none: a directory
    /// or a submodule there is no file) and `git cat-file blob` of
    /// `<commit>:<path>`, each a local read within 10 s. `None` when that
    /// commit has no such file. The text is held to cli-core's rules for
    /// a small file: at most [`MAX_FILE_BYTES`], UTF-8. exec's capture
    /// keeps text and writes U+FFFD for bytes that aren't UTF-8, so a
    /// U+FFFD counts as not UTF-8 here.
    ///
    /// # Errors
    ///
    /// [`RepoError::Ref`] for a ref starting with `-` or one git doesn't
    /// know as a commit (`rev-parse` exiting 1); [`RepoError::Blob`] for a file too big or not
    /// UTF-8; [`RepoError::Git`] when git fails otherwise, inside
    /// [`RepoError::Stopped`] for a cancelled or timed-out read and
    /// [`RepoError::NotRun`] when git can't be run.
    pub async fn file_at(
        &self,
        reference: &str,
        path: &str,
        token: &CancellationToken,
    ) -> Result<Option<String>, RepoError> {
        let commit = self.commit(reference, token).await?;
        let object = format!("{commit}:{path}");
        // Whether the commit has the file: `ls-tree` lists the path, a
        // blob, or nothing (exit 0 either way), with `-l` the blob's size
        // too (<https://git-scm.com/docs/git-ls-tree#_output_format>); then
        // `cat-file` failing is git's failure, never "no file".
        let cmd = self
            .git()
            .arg("ls-tree")
            .arg("-l")
            .shown_value(&commit)
            .arg("--")
            .shown_value(path);
        let listed = self.read(cmd, token).await?;
        let listed = checked(listed, RepoError::Git)?;
        // `<mode> blob <object> <size>\t<path>`.
        let mut fields = listed.stdout.split_whitespace().skip(1);
        if fields.next() != Some("blob") {
            return Ok(None);
        }
        let shown = format!("{reference}:{path}");
        // `BAD` for an object that is missing or damaged, still with exit 0
        // (docs/platform-notes/git-ls-tree.md): `cat-file` then says what
        // is wrong with it.
        let size: Option<usize> = fields.nth(1).and_then(|size| size.parse().ok());
        if size.is_some_and(|size| size > MAX_FILE_BYTES) {
            return Err(RepoError::Blob(format!(
                "{shown} is bigger than {MAX_FILE_BYTES} bytes"
            )));
        }
        let cmd = self.git().arg("cat-file").arg("blob").shown_value(&object);
        let blob = self.read(cmd, token).await?;
        let blob = checked(blob, RepoError::Git)?;
        let Some(size) = size else {
            return Err(RepoError::Git(format!(
                "git ls-tree -l {shown}: {:?}",
                listed.stdout
            )));
        };
        if blob.stdout.len() != size || blob.stdout.contains('\u{fffd}') {
            return Err(RepoError::Blob(format!("{shown} isn't UTF-8")));
        }
        Ok(Some(blob.stdout))
    }

    /// The full id of the commit `reference` names (repo spec, amended
    /// 2026-12-14 for ops' update records): `git rev-parse --verify
    /// --quiet <ref>^{commit}`, a local read within 10 s (why not
    /// `--end-of-options`: a ref starting with `-` is refused first, as
    /// branch names are, repo decision 3).
    ///
    /// # Errors
    ///
    /// [`RepoError::Ref`] for a ref starting with `-` or one git doesn't
    /// know as a commit (`rev-parse` exiting 1); [`RepoError::Git`] when
    /// git fails otherwise, inside [`RepoError::Stopped`] for a cancelled
    /// or timed-out read and [`RepoError::NotRun`] when git can't be run.
    pub async fn commit(
        &self,
        reference: &str,
        token: &CancellationToken,
    ) -> Result<String, RepoError> {
        let unknown = || RepoError::Ref {
            reference: reference.escape_debug().to_string(),
            path: self.path.clone(),
        };
        if reference.starts_with('-') {
            return Err(unknown());
        }
        let cmd = self
            .git()
            .arg("rev-parse")
            .arg("--verify")
            .arg("--quiet")
            .shown_value(format!("{reference}^{{commit}}"));
        // `--verify --quiet` exits 1 for a ref that isn't a commit; any
        // other failure (no repository, git's dubious-ownership refusal,
        // 128; a timeout) is git's own, its words kept.
        let commit = self.read(cmd, token).await?;
        if commit.outcome.ending == Ending::Exited(1) {
            return Err(unknown());
        }
        let commit = checked(commit, RepoError::Git)?;
        Ok(commit.stdout.trim().to_owned())
    }

    /// Whether the commit `ancestor` is in `descendant`'s history (itself
    /// included; repo spec, amended 2026-12-14 for ops' update records):
    /// `git merge-base --is-ancestor`, which exits 0 when it is and 1
    /// when it isn't
    /// (<https://git-scm.com/docs/git-merge-base#Documentation/git-merge-base.txt---is-ancestor>),
    /// a local read within 10 s. Both are full commit ids the caller
    /// read; one starting with `-` is refused before git runs, as
    /// [`Repo::commit`] refuses one, since `merge-base` would read it as
    /// an option.
    ///
    /// # Errors
    ///
    /// [`RepoError::Ref`] for a commit starting with `-`, the first such;
    /// [`RepoError::Git`] for any other ending: a commit git doesn't have
    /// (128), no repository; inside [`RepoError::Stopped`] for a
    /// cancelled or timed-out read and [`RepoError::NotRun`] when git
    /// can't be run.
    pub async fn is_ancestor(
        &self,
        ancestor: &str,
        descendant: &str,
        token: &CancellationToken,
    ) -> Result<bool, RepoError> {
        if let Some(option) = [ancestor, descendant]
            .into_iter()
            .find(|commit| commit.starts_with('-'))
        {
            return Err(RepoError::Ref {
                reference: option.escape_debug().to_string(),
                path: self.path.clone(),
            });
        }
        let cmd = self
            .git()
            .arg("merge-base")
            .arg("--is-ancestor")
            .shown_value(ancestor)
            .shown_value(descendant);
        let ran = self.read(cmd, token).await?;
        if ran.outcome.ending == Ending::Exited(1) {
            return Ok(false);
        }
        let _ran = checked(ran, RepoError::Git)?;
        Ok(true)
    }

    /// Refuse a branch name before it reaches any other git command
    /// (repo spec, decision 3): one starting with `-` (git would read it
    /// as an option), and one `git check-ref-format --branch` rejects or
    /// rewrites (it expands `@{-1}`; the printed name must be the given
    /// one).
    ///
    /// # Errors
    ///
    /// [`RepoError::BranchName`], the name escaped; [`RepoError::Git`]
    /// inside [`RepoError::Stopped`] for a cancelled or timed-out read
    /// and [`RepoError::NotRun`] when git can't be run.
    pub async fn check_branch_name(
        &self,
        name: &str,
        token: &CancellationToken,
    ) -> Result<(), RepoError> {
        let refused = || RepoError::BranchName(name.escape_debug().to_string());
        if name.starts_with('-') {
            return Err(refused());
        }
        let cmd = self
            .git()
            .arg("check-ref-format")
            .arg("--branch")
            .shown_value(name);
        let ran = self.read(cmd, token).await?;
        match checked(ran, RepoError::Git) {
            Ok(ran) if ran.stdout.trim_end_matches('\n') == name => Ok(()),
            // git never answered: that says nothing about the name.
            Err(stopped @ RepoError::Stopped(_)) => Err(stopped),
            _ => Err(refused()),
        }
    }
}
