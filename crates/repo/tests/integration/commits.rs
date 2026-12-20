//! `Repo::commit` and `Repo::is_ancestor` (repo spec, amended 2026-12-14
//! for ops' update records): a ref's full commit id, and whether one
//! commit is in another's history, in a temporary repository made with
//! the host's git.

use crate::common;

use std::path::Path;
use std::process::Command;

use sb_repo::{Repo, RepoError};
use tokio_util::sync::CancellationToken;

/// `git <args>` in `dir`, which must succeed, its stdout trimmed, with
/// none of the host's git settings (as `file_at.rs`'s helper).
fn git(dir: &Path, args: &[&str]) -> String {
    let out = common::isolate(&mut Command::new("git"))
        .args(["-c", "user.name=sb", "-c", "user.email=sb@example.invalid"])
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Two commits on `master`, and `other`, an unrelated root commit.
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let work = dir.path();
    git(work, &["init", "--quiet"]);
    for name in ["one", "two"] {
        std::fs::write(work.join(name), "x\n").expect("write");
        git(work, &["add", "."]);
        git(work, &["commit", "--quiet", "-m", name]);
    }
    git(work, &["checkout", "--quiet", "--orphan", "other"]);
    git(work, &["commit", "--quiet", "-m", "unrelated"]);
    git(work, &["checkout", "--quiet", "master"]);
    dir
}

fn open(path: &Path, bin: &Path) -> Repo {
    Repo::open("Saltbox", path)
        .expect("open")
        .with_git(common::isolated_git(bin))
}

/// A ref's full id; one git doesn't know, or starting with `-`, is the
/// ref's error.
#[tokio::test]
async fn a_refs_full_commit_id() {
    let dir = fixture();
    let bin = tempfile::tempdir().expect("bin");
    let repo = open(dir.path(), bin.path());
    let token = CancellationToken::new();
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    assert_eq!(repo.commit("HEAD", &token).await.expect("HEAD"), head);
    assert_eq!(repo.commit(&head[..7], &token).await.expect("short"), head);
    for reference in ["nope", "-p", &"3".repeat(40)] {
        let err = repo.commit(reference, &token).await.expect_err(reference);
        assert!(matches!(err, RepoError::Ref { .. }), "{reference}: {err:?}");
    }
}

/// A commit is its descendant's ancestor and its own; not the other way,
/// nor on unrelated history.
#[tokio::test]
async fn whether_a_commit_is_an_ancestor() {
    let dir = fixture();
    let bin = tempfile::tempdir().expect("bin");
    let repo = open(dir.path(), bin.path());
    let token = CancellationToken::new();
    let first = git(dir.path(), &["rev-parse", "HEAD~1"]);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let other = git(dir.path(), &["rev-parse", "other"]);
    let ancestor = async |of: &str, to: &str| repo.is_ancestor(of, to, &token).await.expect("read");
    assert!(ancestor(&first, &head).await);
    assert!(ancestor(&head, &head).await);
    assert!(!ancestor(&head, &first).await);
    assert!(!ancestor(&other, &head).await);
    let missing = "3".repeat(40);
    let err = repo
        .is_ancestor(&missing, &head, &token)
        .await
        .expect_err("a commit git doesn't have");
    assert!(matches!(err, RepoError::Git(_)), "{err:?}");
}

/// A read stopped before git answered (its token cancelled; past the
/// read limit the same) is [`RepoError::Stopped`] around the error it
/// would otherwise be, its words those: the commit, its file, HEAD and
/// the ancestor check. A branch name's check too, and doesn't call the
/// name invalid.
#[tokio::test]
async fn a_stopped_read_is_told_apart() {
    let dir = fixture();
    let bin = tempfile::tempdir().expect("bin");
    let repo = open(dir.path(), bin.path());
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let errors = [
        repo.commit("HEAD", &cancelled).await.expect_err("commit"),
        repo.file_at(&head, "one", &cancelled)
            .await
            .expect_err("file_at"),
        repo.head(&cancelled).await.expect_err("head"),
        repo.is_ancestor(&head, &head, &cancelled)
            .await
            .expect_err("is_ancestor"),
        repo.check_branch_name("master", &cancelled)
            .await
            .expect_err("check_branch_name"),
    ];
    for err in &errors {
        let RepoError::Stopped(inner) = err else {
            panic!("not stopped: {err:?}");
        };
        assert_eq!(err.to_string(), inner.to_string());
        assert!(err.may_answer_later(), "{err:?}");
    }
    assert!(
        errors[2]
            .to_string()
            .starts_with("error occurred while trying to get the git commit hash: "),
        "{}",
        errors[2]
    );
    let name = errors[4].to_string();
    assert!(!name.contains("not a valid branch name"), "{name}");
}

/// A git that can't be run (the program missing) may answer next time,
/// as a stopped read may, its words those of the error it is otherwise;
/// git's own refusal (a commit it doesn't have) won't.
#[tokio::test]
async fn a_git_that_cant_be_run_may_answer_later() {
    let dir = fixture();
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let token = CancellationToken::new();
    let missing = dir.path().join("no-such-git");
    let repo = Repo::open("Saltbox", dir.path())
        .expect("open")
        .with_git(&missing);
    let errors = [
        repo.commit("HEAD", &token).await.expect_err("commit"),
        repo.file_at(&head, "one", &token)
            .await
            .expect_err("file_at"),
        repo.head(&token).await.expect_err("head"),
        repo.is_ancestor(&head, &head, &token)
            .await
            .expect_err("is_ancestor"),
        repo.check_branch_name("master", &token)
            .await
            .expect_err("check_branch_name"),
    ];
    for err in &errors {
        assert!(err.may_answer_later(), "{err:?}");
        assert!(
            err.to_string().contains(&missing.display().to_string()),
            "{err}"
        );
    }
    assert!(
        errors[2]
            .to_string()
            .starts_with("error occurred while trying to get the git commit hash: "),
        "{}",
        errors[2]
    );
    let bin = tempfile::tempdir().expect("bin");
    let refused = open(dir.path(), bin.path())
        .is_ancestor(&"3".repeat(40), &head, &token)
        .await
        .expect_err("a commit git doesn't have");
    assert!(!refused.may_answer_later(), "{refused:?}");
}

/// A commit starting with `-` is the ref's error, on either side, before
/// git runs: `merge-base` would read it as an option.
#[tokio::test]
async fn a_commit_starting_with_a_dash_never_reaches_merge_base() {
    let dir = fixture();
    let bin = tempfile::tempdir().expect("bin");
    let repo = open(dir.path(), bin.path());
    let token = CancellationToken::new();
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    for (ancestor, descendant) in [("-p", head.as_str()), (head.as_str(), "--help")] {
        let err = repo
            .is_ancestor(ancestor, descendant, &token)
            .await
            .expect_err("refused");
        assert!(
            matches!(&err, RepoError::Ref { reference, .. } if reference.starts_with('-')),
            "{ancestor} {descendant}: {err:?}"
        );
    }
}
