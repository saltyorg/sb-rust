//! The lookup order on invented checkouts (the announcement-conditions
//! spec, "Inputs", D23).

use std::path::Path;

use super::*;
use crate::roles::metadata::Instances;

/// `text` written at `root/relative`, its folders made.
fn put(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

/// A schema 1 file whose single instance names where it was read.
fn file(instance: &str) -> String {
    format!("schema: 1\ninstances:\n  single: \"{instance}\"\n")
}

fn retired(instance: &str) -> String {
    format!("{}retired: \"2027-01-02\"\n", file(instance))
}

fn single(answer: &Answer) -> &str {
    match answer.as_ref().map(|m| &m.instances) {
        Ok(Instances::Single(name)) => name,
        other => panic!("{other:?}"),
    }
}

#[test]
fn sandbox_then_saltbox_roles_then_resources_first_wins() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (sandbox, saltbox) = (dir.path().join("sandbox"), dir.path().join("saltbox"));
    put(&sandbox, "roles/a/meta/saltbox_role.yml", &file("sandbox"));
    put(&saltbox, "roles/a/meta/saltbox_role.yml", &file("saltbox"));
    put(&saltbox, "roles/b/meta/saltbox_role.yml", &file("saltbox"));
    put(
        &saltbox,
        "resources/roles/b/meta/saltbox_role.yml",
        &file("resources"),
    );
    put(
        &saltbox,
        "resources/roles/c/meta/saltbox_role.yml",
        &file("resources"),
    );
    put(
        &sandbox,
        "resources/roles/d/meta/saltbox_role.yml",
        &file("not read"),
    );
    let roles = Roles::sandbox(&sandbox, &saltbox);
    assert_eq!(single(&roles.metadata("a")), "sandbox");
    assert_eq!(single(&roles.metadata("b")), "saltbox");
    assert_eq!(single(&roles.metadata("c")), "resources");
    assert!(
        roles.metadata("d").is_err(),
        "Sandbox's Ansible reads no resources/roles of its own"
    );
    let saltbox_only = Roles::saltbox(&saltbox);
    assert_eq!(single(&saltbox_only.metadata("a")), "saltbox");
}

#[test]
fn a_role_folder_without_metadata_is_passed_over() {
    // As Saltbox's `saltbox_role_defaults` plugin: the first file found
    // wins, so a role's variables come from the first metadata file even
    // when an earlier directory has the role's tasks.
    let dir = tempfile::tempdir().expect("temp dir");
    let (sandbox, saltbox) = (dir.path().join("sandbox"), dir.path().join("saltbox"));
    std::fs::create_dir_all(sandbox.join("roles/a/tasks")).expect("mkdir");
    put(&saltbox, "roles/a/meta/saltbox_role.yml", &file("saltbox"));
    assert_eq!(
        single(&Roles::sandbox(&sandbox, &saltbox).metadata("a")),
        "saltbox"
    );
}

#[test]
fn retired_files_are_the_fallback_in_the_same_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (sandbox, saltbox) = (dir.path().join("sandbox"), dir.path().join("saltbox"));
    put(&sandbox, "roles_retired/a.yml", &retired("sandbox"));
    put(&saltbox, "roles_retired/a.yml", &retired("saltbox"));
    put(&saltbox, "roles_retired/b.yml", &retired("saltbox"));
    put(&saltbox, "roles/c/meta/saltbox_role.yml", &file("live"));
    put(&sandbox, "roles_retired/c.yml", &retired("retired"));
    let roles = Roles::sandbox(&sandbox, &saltbox);
    assert_eq!(single(&roles.metadata("a")), "sandbox");
    assert_eq!(single(&roles.metadata("b")), "saltbox");
    assert_eq!(
        roles.metadata("b").map(|m| m.retired.clone()),
        Ok(Some("2027-01-02".to_string()))
    );
    assert_eq!(single(&roles.metadata("c")), "live", "a live role wins");
    let reason = roles.metadata("z").expect_err("nowhere");
    assert_eq!(&*reason, "no roles directory has role z");
}

#[test]
fn a_name_that_isnt_a_role_reaches_no_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    put(dir.path(), "x/meta/saltbox_role.yml", &file("escaped"));
    let roles = Roles::saltbox(&dir.path().join("saltbox"));
    for name in ["../x", "", "A", "a/b", "1a"] {
        assert_eq!(
            roles.metadata(name).expect_err(name).to_string(),
            format!("`{name}` isn't a role name")
        );
    }
}

#[test]
fn a_file_in_place_of_roles_is_absent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let saltbox = dir.path().join("saltbox");
    put(&saltbox, "roles", "a file where the folder goes");
    assert_eq!(
        &*Roles::saltbox(&saltbox).metadata("a").expect_err("absent"),
        "no roles directory has role a"
    );
}

#[test]
fn a_folder_that_cant_be_checked_is_unknown() {
    let dir = tempfile::tempdir().expect("temp dir");
    let saltbox = dir.path().join("saltbox");
    std::fs::create_dir_all(saltbox.join("roles")).expect("mkdir");
    std::os::unix::fs::symlink("a", saltbox.join("roles/a")).expect("link loop");
    put(
        &saltbox,
        "resources/roles/a/meta/saltbox_role.yml",
        &file("later"),
    );
    let reason = Roles::saltbox(&saltbox).metadata("a").expect_err("loop");
    assert!(
        reason.contains("roles/a/meta/saltbox_role.yml can't be read: "),
        "{reason}"
    );
}

#[test]
fn each_role_is_read_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let saltbox = dir.path().join("saltbox");
    put(&saltbox, "roles/a/meta/saltbox_role.yml", &file("first"));
    let roles = Roles::saltbox(&saltbox);
    assert_eq!(single(&roles.metadata("a")), "first");
    put(&saltbox, "roles/a/meta/saltbox_role.yml", &file("second"));
    assert_eq!(single(&roles.metadata("a")), "first");
}
