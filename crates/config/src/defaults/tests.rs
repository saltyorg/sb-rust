use std::os::unix::fs::MetadataExt as _;

use super::*;
use crate::run::FILES;

fn providers() -> File {
    *FILES
        .iter()
        .find(|file| file.path == "providers.yml")
        .expect("providers.yml")
}

fn with_default(text: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir(root.path().join("defaults")).expect("defaults");
    std::fs::write(root.path().join("defaults/providers.yml.default"), text).expect("default");
    root
}

#[test]
fn a_missing_file_is_copied_0600() {
    let root = with_default("duckdns:\n  token:\n");
    assert_eq!(copy_default(root.path(), providers()), CopyOutcome::Copied);
    let path = root.path().join("providers.yml");
    assert_eq!(
        std::fs::read_to_string(&path).expect("copy"),
        "duckdns:\n  token:\n"
    );
    let meta = std::fs::metadata(&path).expect("meta");
    assert_eq!(meta.mode() & 0o7777, 0o600);
    assert_eq!(meta.nlink(), 1, "the temporary name is gone");
}

#[test]
fn a_present_file_is_left_alone() {
    let root = with_default("default\n");
    std::fs::write(root.path().join("providers.yml"), "mine\n").expect("mine");
    assert_eq!(
        copy_default(root.path(), providers()),
        CopyOutcome::NotNeeded
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("providers.yml")).expect("mine"),
        "mine\n"
    );
}

#[test]
fn a_file_without_a_default_entry_is_left_alone() {
    let root = with_default("default\n");
    let motd = *FILES
        .iter()
        .find(|file| file.path == "motd.yml")
        .expect("motd.yml");
    assert_eq!(copy_default(root.path(), motd), CopyOutcome::NotNeeded);
    assert!(!root.path().join("motd.yml").exists());
}

/// One root serves a run's files: opened by the first file with a
/// default entry (not by one without), and that open kept for the
/// next, so a root moved away meanwhile is still the one written in.
#[test]
fn a_root_is_opened_once_for_every_file() {
    let root = with_default("duckdns:\n  token:\n");
    let shared = Root::new(root.path());
    let motd = *FILES
        .iter()
        .find(|file| file.path == "motd.yml")
        .expect("motd.yml");
    assert_eq!(copy_default_in(&shared, motd), CopyOutcome::NotNeeded);
    assert!(shared.opened.get().is_none(), "no default, no open");
    std::fs::write(root.path().join("providers.yml"), "mine\n").expect("mine");
    assert_eq!(
        copy_default_in(&shared, providers()),
        CopyOutcome::NotNeeded
    );
    assert!(shared.opened.get().is_some_and(Result::is_ok));
    // The root moves away; the open root is still the one copied into.
    let moved = tempfile::tempdir().expect("moved");
    let elsewhere = moved.path().join("saltbox");
    std::fs::rename(root.path(), &elsewhere).expect("move");
    std::fs::remove_file(elsewhere.join("providers.yml")).expect("remove");
    assert_eq!(copy_default_in(&shared, providers()), CopyOutcome::Copied);
    assert!(elsewhere.join("providers.yml").exists());
    assert!(!root.path().exists());
    std::fs::rename(&elsewhere, root.path()).expect("move back");
}

/// A Saltbox root that isn't there needs no copy: the file's check
/// reports it missing.
#[test]
fn a_missing_root_needs_no_copy() {
    let root = tempfile::tempdir().expect("root");
    let gone = root.path().join("gone");
    assert_eq!(copy_default(&gone, providers()), CopyOutcome::NotNeeded);
    assert!(!gone.exists());
}

/// A Saltbox root reached through a link is never written in, and
/// says so only for a file that is missing: one that is there needs
/// no copy (the maintainer, 2026-11-22).
#[test]
fn a_root_through_a_link_fails_only_for_a_missing_file() {
    let real = with_default("duckdns:\n  token:\n");
    let links = tempfile::tempdir().expect("links");
    let linked = links.path().join("saltbox");
    std::os::unix::fs::symlink(real.path(), &linked).expect("link");
    let shared = Root::new(&linked);
    std::fs::write(real.path().join("providers.yml"), "mine\n").expect("mine");
    assert_eq!(
        copy_default_in(&shared, providers()),
        CopyOutcome::NotNeeded
    );
    assert_eq!(
        std::fs::read_to_string(real.path().join("providers.yml")).expect("mine"),
        "mine\n"
    );
    std::fs::remove_file(real.path().join("providers.yml")).expect("remove");
    let refused = copy_default_in(&shared, providers());
    assert!(
        matches!(&refused, CopyOutcome::Failed(why)
            if why.starts_with("the Saltbox root can't be opened without following a link: ")),
        "{refused:?}"
    );
    assert!(!real.path().join("providers.yml").exists());
}

#[test]
fn a_missing_default_copies_nothing() {
    let root = tempfile::tempdir().expect("root");
    assert_eq!(
        copy_default(root.path(), providers()),
        CopyOutcome::NoDefault
    );
    assert!(!root.path().join("providers.yml").exists());
}

/// A file that appears between the look and the link is kept: the
/// link never replaces it, and the temporary file goes.
#[test]
fn a_file_made_meanwhile_is_kept() {
    let root = tempfile::tempdir().expect("root");
    std::fs::write(root.path().join("providers.yml"), "theirs\n").expect("theirs");
    let dir = open_folder(root.path()).expect("dir");
    assert!(!write_new(&dir, "providers.yml", b"ours\n", (0, 0)).expect("write"));
    assert_eq!(
        std::fs::read_to_string(root.path().join("providers.yml")).expect("theirs"),
        "theirs\n"
    );
    assert_eq!(std::fs::read_dir(root.path()).expect("dir").count(), 1);
}

/// A default of exactly cli-core's cap is copied whole.
#[test]
fn a_default_at_the_cap_is_copied() {
    let text = "x".repeat(MAX_FILE_BYTES);
    let root = with_default(&text);
    assert_eq!(copy_default(root.path(), providers()), CopyOutcome::Copied);
    assert_eq!(
        std::fs::read_to_string(root.path().join("providers.yml")).expect("copy"),
        text
    );
}

/// A default over the cap, or not a regular file, or reached through
/// a link, is refused with its reason, and nothing is copied.
#[test]
fn a_default_that_cant_be_read_fails() {
    let root = with_default(&"x".repeat(MAX_FILE_BYTES + 1));
    let CopyOutcome::Failed(why) = copy_default(root.path(), providers()) else {
        panic!("not refused");
    };
    assert!(why.contains("larger than"), "{why}");
    assert!(!root.path().join("providers.yml").exists());
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir_all(root.path().join("defaults/providers.yml.default")).expect("dir");
    let CopyOutcome::Failed(why) = copy_default(root.path(), providers()) else {
        panic!("not refused");
    };
    assert!(why.contains("not a regular file"), "{why}");
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir(root.path().join("defaults")).expect("defaults");
    std::fs::write(root.path().join("real.default"), "x\n").expect("real");
    std::os::unix::fs::symlink(
        root.path().join("real.default"),
        root.path().join("defaults/providers.yml.default"),
    )
    .expect("link");
    assert!(matches!(
        copy_default(root.path(), providers()),
        CopyOutcome::Failed(_)
    ));
    assert!(!root.path().join("providers.yml").exists());
}

/// A default with another hard link (a file linked in from
/// elsewhere) is refused, and nothing is copied, as `sb config`'s
/// restore refuses one.
#[test]
fn a_hard_linked_default_is_refused() {
    let root = with_default("duckdns:\n  token:\n");
    std::fs::hard_link(
        root.path().join("defaults/providers.yml.default"),
        root.path().join("elsewhere"),
    )
    .expect("hard link");
    let CopyOutcome::Failed(why) = copy_default(root.path(), providers()) else {
        panic!("not refused");
    };
    assert!(why.contains("has other hard links"), "{why}");
    assert!(!root.path().join("providers.yml").exists());
}

/// A FIFO as the default is refused at once: opened without
/// blocking, then not a regular file.
#[test]
fn a_fifo_default_is_refused_without_waiting() {
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir(root.path().join("defaults")).expect("defaults");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        root.path().join("defaults/providers.yml.default"),
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .expect("fifo");
    let CopyOutcome::Failed(why) = copy_default(root.path(), providers()) else {
        panic!("not refused");
    };
    assert!(why.contains("not a regular file"), "{why}");
    assert!(!root.path().join("providers.yml").exists());
}

#[test]
fn a_test_build_never_writes_under_srv() {
    assert!(matches!(
        copy_default(Path::new("/srv/git/saltbox"), providers()),
        CopyOutcome::Failed(_)
    ));
}
