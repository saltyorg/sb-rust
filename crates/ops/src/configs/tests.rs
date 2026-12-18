use super::*;

/// A root with `defaults/<name>` holding `text`, listed: its handles
/// and the one entry.
fn listed(dir: &Path, name: &str, text: &str) -> (PathBuf, Held, Entry) {
    let root = dir.join("saltbox");
    std::fs::create_dir_all(root.join("defaults")).expect("defaults");
    std::fs::write(root.join("defaults").join(name), text).expect("default");
    let (held, mut found) = defaults(&root, RootLink::Refuse)
        .expect("listed")
        .expect("a root");
    assert_eq!(found.len(), 1);
    let entry = found.remove(0);
    (root, held, entry)
}

/// A link planted at the destination after the `lstat` (sb-go's
/// `TestCopyConfigFileRejectsExistingSymlink`): the exclusive create
/// refuses it, and its target is untouched.
#[test]
fn a_copy_never_follows_a_planted_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, held, entry) = listed(dir.path(), "accounts.yml.default", "user: seed\n");
    let target = dir.path().join("target");
    std::fs::write(&target, "kept\n").expect("target");
    let config = root.join("accounts.yml");
    std::os::unix::fs::symlink(&target, &config).expect("link");
    let source = open_default(&held, &entry).expect("default");
    let err = copy(source, &held, &entry).expect_err("refused");
    assert!(
        err.to_string().starts_with(&format!(
            "error creating destination file {}: ",
            config.display()
        )),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&target).expect("target"), "kept\n");
}

/// The root swapped for a link to another folder after it was listed:
/// the files secured are the listed root's, and a file of the same
/// name in the link's target keeps its mode.
#[test]
fn a_root_swapped_after_its_listing_is_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("saltbox");
    let listed = dir.path().join("listed");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(root.join("defaults")).expect("defaults");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    std::fs::write(root.join("defaults/settings.yml.default"), "d\n").expect("default");
    for folder in [&root, &elsewhere] {
        let path = folder.join("settings.yml");
        std::fs::write(&path, "x\n").expect("settings");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    }
    secure_existing_with(&root, || {
        std::fs::rename(&root, &listed).expect("move away");
        std::os::unix::fs::symlink(&elsewhere, &root).expect("swap in a link");
    })
    .expect("secured");
    let mode = |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(&elsewhere.join("settings.yml")), 0o644);
    assert_eq!(mode(&listed.join("settings.yml")), 0o600);
}

/// A default that can't be read leaves no copy behind; one that
/// can't be opened names it.
#[test]
fn a_failed_copy_leaves_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, held, entry) = listed(dir.path(), "settings.yml.default", "default\n");
    let config = root.join("settings.yml");
    // A directory opens, then fails the read.
    let unreadable = File::open(dir.path()).expect("a directory");
    let err = copy(unreadable, &held, &entry).expect_err("read fails");
    assert!(
        err.to_string().starts_with(&format!(
            "error copying file {} to {}: ",
            entry.default.display(),
            config.display()
        )),
        "{err}"
    );
    assert!(std::fs::symlink_metadata(&config).is_err());
    std::fs::remove_file(&entry.default).expect("gone");
    let err = open_default(&held, &entry).expect_err("no source");
    assert!(
        err.to_string().starts_with(&format!(
            "error opening source file {}: ",
            entry.default.display()
        )),
        "{err}"
    );
    assert!(std::fs::symlink_metadata(&config).is_err());
}

/// A regular file where the root should be fails with `Not a directory`,
/// never the symlink refusal.
#[test]
fn a_regular_file_root_with_refuse_reports_not_a_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("not-a-dir");
    std::fs::write(&file, "x").expect("write");
    let err = defaults(&file, RootLink::Refuse).expect_err("not a dir");
    assert_eq!(
        err.to_string(),
        "error listing default config files: Not a directory (os error 20)"
    );
}

/// A symlinked root passed with a trailing slash is still refused.
#[test]
fn a_linked_root_with_trailing_slash_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    std::fs::create_dir_all(target.join("defaults")).expect("defaults");
    let link = dir.path().join("saltbox");
    std::os::unix::fs::symlink(&target, &link).expect("link");
    let with_slash = PathBuf::from(format!("{}/", link.display()));
    let err = defaults(&with_slash, RootLink::Refuse).expect_err("refused");
    assert_eq!(
        err.to_string(),
        format!(
            "error listing default config files: {} must not be a symlink",
            link.display()
        )
    );
}
