use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::*;

/// A Saltbox root with an empty `.git/hooks`; the root and the hooks
/// directory.
fn root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = dir.path().join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("hooks");
    (dir, hooks)
}

/// The script's link for `name`, to `root`'s wrapper.
fn ours(root: &Path, hooks: &Path, name: &str) {
    symlink(root.join("bin/git/hooks-wrapper"), hooks.join(name)).expect("link");
}

/// `.git/hooks`' names, sorted.
fn listed(hooks: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(hooks)
        .expect("read")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// The script's links go (dangling or not), and only they: a link to
/// another target, a link to a wrapper in another root, a regular
/// file and git's samples stay; a moved hook is renamed back, and one
/// whose name is taken is kept, warned about. A second run changes
/// nothing.
#[test]
fn only_the_scripts_links_go_and_moved_hooks_come_back() {
    let (dir, hooks) = root();
    let root = dir.path();
    for name in ["commit-msg", "post-merge", "pre-commit", "pre-push"] {
        ours(root, &hooks, name);
    }
    std::fs::write(hooks.join("pre-commit.local"), "#!/bin/sh\n").expect("moved");
    // Foreign: another target, and the wrapper of another root.
    symlink("invented-hook", hooks.join("post-checkout")).expect("link");
    symlink("/elsewhere/bin/git/hooks-wrapper", hooks.join("pre-rebase")).expect("link");
    // The user's own hook in place again, its old one moved aside.
    std::fs::write(hooks.join("update"), "#!/bin/sh\n").expect("user's");
    std::fs::write(hooks.join("update.local"), "#!/bin/sh\n").expect("moved");
    std::fs::write(hooks.join("pre-commit.sample"), "#!/bin/sh\n").expect("sample");
    assert_eq!(
        clean(root),
        [
            Cleaned::Removed("commit-msg".to_owned()),
            Cleaned::Removed("post-merge".to_owned()),
            Cleaned::Removed("pre-commit".to_owned()),
            Cleaned::Removed("pre-push".to_owned()),
            Cleaned::Restored("pre-commit".to_owned()),
            Cleaned::Kept("update".to_owned()),
        ]
    );
    assert_eq!(
        listed(&hooks),
        [
            "post-checkout",
            "pre-commit",
            "pre-commit.sample",
            "pre-rebase",
            "update",
            "update.local"
        ]
    );
    assert!(
        std::fs::symlink_metadata(hooks.join("pre-commit"))
            .expect("restored")
            .is_file()
    );
    assert_eq!(clean(root), []);
}

/// No link of the script's: nothing changes, a `.local` file
/// included; no `.git/hooks`, or none at all, is nothing to clean.
#[test]
fn without_the_scripts_links_nothing_changes() {
    let (dir, hooks) = root();
    std::fs::write(hooks.join("pre-commit.local"), "#!/bin/sh\n").expect("local");
    assert_eq!(clean(dir.path()), []);
    assert_eq!(listed(&hooks), ["pre-commit.local"]);
    let bare = tempfile::tempdir().expect("tempdir");
    assert_eq!(clean(bare.path()), []);
    std::fs::write(bare.path().join(".git"), "gitdir: elsewhere\n").expect(".git file");
    assert_eq!(clean(bare.path()), []);
}

/// The root reached through a symlink: links to the real path (as
/// git's `--show-toplevel` prints it) and to the path as given both
/// count; a `.local` that is itself a link isn't renamed.
#[test]
fn links_to_the_canonical_root_count_too() {
    let (dir, hooks) = root();
    let real = dir.path().canonicalize().expect("real");
    let outer = tempfile::tempdir().expect("tempdir");
    let given = outer.path().join("saltbox");
    symlink(&real, &given).expect("root link");
    ours(&real, &hooks, "pre-push");
    ours(&given, &hooks, "post-merge");
    symlink("invented-hook", hooks.join("pre-push.local")).expect("local link");
    assert_eq!(
        clean(&given),
        [
            Cleaned::Removed("post-merge".to_owned()),
            Cleaned::Removed("pre-push".to_owned()),
        ]
    );
    assert_eq!(listed(&hooks), ["pre-push.local"]);
}

/// `.git/hooks` or `.git` a symlink: one warning, nothing followed,
/// the script's link behind it left as it is.
#[test]
fn a_symlinked_hooks_directory_or_git_directory_is_left_alone() {
    let (dir, hooks) = root();
    let root = dir.path();
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let real = elsewhere.path().join("hooks");
    std::fs::create_dir(&real).expect("real hooks");
    ours(root, &real, "pre-push");
    std::fs::remove_dir(&hooks).expect("empty");
    symlink(&real, &hooks).expect("hooks link");
    let warned = |path: &str| {
        vec![Cleaned::Failed {
            path: path.to_owned(),
            cause: A_SYMLINK.to_owned(),
        }]
    };
    assert_eq!(clean(root), warned(".git/hooks"));
    assert_eq!(listed(&real), ["pre-push"]);
    let git = elsewhere.path().join("git");
    std::fs::create_dir(&git).expect("git");
    std::fs::remove_file(&hooks).expect("hooks link");
    std::fs::remove_dir(root.join(".git")).expect("empty .git");
    std::fs::rename(&real, git.join("hooks")).expect("move");
    symlink(&git, root.join(".git")).expect(".git link");
    assert_eq!(clean(root), warned(".git"));
    assert_eq!(listed(&git.join("hooks")), ["pre-push"]);
}
