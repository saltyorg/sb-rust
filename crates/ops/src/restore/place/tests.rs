use std::os::unix::fs::{MetadataExt as _, symlink};

use super::*;

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).expect("metadata").mode() & 0o7777
}

/// The names left in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("list")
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

#[test]
fn a_file_lands_at_the_root_with_mode_0600() {
    let root = tempfile::tempdir().expect("root");
    place(root.path(), "settings.yml", b"a: 1\n").expect("placed");
    let path = root.path().join("settings.yml");
    assert_eq!(fs::read(&path).expect("read"), b"a: 1\n");
    assert_eq!(mode(&path), 0o600);
    assert_eq!(
        names(root.path()),
        ["settings.yml"],
        "no temporary file left"
    );
}

#[test]
fn a_missing_root_is_created_0755() {
    let parent = tempfile::tempdir().expect("parent");
    let root = parent.path().join("git/saltbox");
    place(&root, "accounts.yml", b"x").expect("placed");
    assert_eq!(mode(&root), 0o755);
    assert_eq!(fs::read(root.join("accounts.yml")).expect("read"), b"x");
}

/// An existing root keeps its mode: restore only sets it when it
/// creates it.
#[test]
fn an_existing_root_keeps_its_mode() {
    let root = tempfile::tempdir().expect("root");
    fs::set_permissions(root.path(), Permissions::from_mode(0o750)).expect("chmod");
    place(root.path(), "motd.yml", b"x").expect("placed");
    assert_eq!(mode(root.path()), 0o750);
}

#[test]
fn an_existing_file_is_overwritten() {
    let root = tempfile::tempdir().expect("root");
    let path = root.path().join("rclone.conf");
    fs::write(&path, "old").expect("old");
    fs::set_permissions(&path, Permissions::from_mode(0o644)).expect("chmod");
    place(root.path(), "rclone.conf", b"new").expect("placed");
    assert_eq!(fs::read(&path).expect("read"), b"new");
    assert_eq!(mode(&path), 0o600);
}

/// A link at the name is replaced by the file; what it pointed to is
/// left as it was.
#[test]
fn a_link_at_the_name_is_replaced_not_followed() {
    let root = tempfile::tempdir().expect("root");
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let target = elsewhere.path().join("target");
    fs::write(&target, "untouched").expect("target");
    let path = root.path().join("localhost.yml");
    symlink(&target, &path).expect("link");
    place(root.path(), "localhost.yml", b"restored").expect("placed");
    assert!(
        !fs::symlink_metadata(&path)
            .expect("meta")
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&path).expect("read"), b"restored");
    assert_eq!(fs::read(&target).expect("target"), b"untouched");
}

/// A root that is a link (one swapped in for the Saltbox root) is
/// refused: nothing is written through it, its target left as it was.
#[test]
fn a_root_that_is_a_link_is_refused() {
    let parent = tempfile::tempdir().expect("parent");
    let elsewhere = parent.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("elsewhere");
    let root = parent.path().join("saltbox");
    symlink(&elsewhere, &root).expect("link");
    let err = place(&root, "settings.yml", b"x").expect_err("refused");
    assert!(
        err.to_string()
            .starts_with(&format!("open {} (never through a link): ", root.display())),
        "{err}"
    );
    assert_eq!(names(&elsewhere), Vec::<String>::new());
    assert!(
        fs::symlink_metadata(&root)
            .expect("meta")
            .file_type()
            .is_symlink()
    );
}

/// A root that is a link (even with a trailing slash) is refused:
/// nothing is written through it, and its target's mode stays untouched.
#[test]
fn a_root_that_is_a_link_with_trailing_slash_is_refused() {
    let parent = tempfile::tempdir().expect("parent");
    let elsewhere = parent.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("elsewhere");
    fs::set_permissions(&elsewhere, Permissions::from_mode(0o700)).expect("chmod");
    let link = parent.path().join("saltbox");
    symlink(&elsewhere, &link).expect("link");
    let with_slash = PathBuf::from(format!("{}/", link.display()));
    let err = place(&with_slash, "settings.yml", b"x").expect_err("refused");
    assert!(
        err.to_string()
            .starts_with(&format!("open {} (never through a link): ", link.display())),
        "{err}"
    );
    assert_eq!(mode(&elsewhere), 0o700);
    assert_eq!(names(&elsewhere), Vec::<String>::new());
}

/// A rename that fails (a directory at the name) leaves no temporary
/// file behind, and the directory as it was.
#[test]
fn a_failed_placement_leaves_no_temporary_file() {
    let root = tempfile::tempdir().expect("root");
    fs::create_dir(root.path().join("providers.yml")).expect("dir");
    assert!(place(root.path(), "providers.yml", b"x").is_err());
    assert_eq!(names(root.path()), ["providers.yml"]);
    assert!(root.path().join("providers.yml").is_dir());
}

/// Only the service's files: a name outside the list, a path among
/// them, writes nothing.
#[test]
fn only_the_restore_files_are_placed() {
    let root = tempfile::tempdir().expect("root");
    for name in ["../escape.yml", "sub/settings.yml", "other.yml", ""] {
        let err = place(root.path(), name, b"x").expect_err(name);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{name}");
    }
    assert_eq!(names(root.path()), Vec::<String>::new());
}

/// sb-go's list and order.
#[test]
fn the_files_are_sb_gos_nine() {
    assert_eq!(
        FILES.join(" "),
        "accounts.yml adv_settings.yml backup_config.yml hetzner_vlan.yml localhost.yml \
         motd.yml providers.yml rclone.conf settings.yml"
    );
}
