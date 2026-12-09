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

/// `all.yml`'s two lines as Saltbox has them.
const ALL_YML: &str = "---\nserver_root_path: \"/\"\n\
     server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n";

/// A Saltbox checkout with `all.yml`, the inventory `inventory` (none when
/// `None`), and roles `sonarr` (multi: sonarr) and `plex` (single: plex).
fn saltbox(inventory: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    put(dir.path(), "inventories/group_vars/all.yml", ALL_YML);
    if let Some(text) = inventory {
        put(dir.path(), "inventories/host_vars/localhost.yml", text);
    }
    put(
        dir.path(),
        "roles/sonarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"sonarr\"]\n",
    );
    put(
        dir.path(),
        "roles/plex/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  single: \"plex\"\n",
    );
    dir
}

/// Role `role`'s instances with the inventory `inventory`.
fn instances(inventory: Option<&str>, role: &str) -> Result<Vec<String>, String> {
    let root = saltbox(inventory);
    let resolver = Resolver::new(root.path());
    resolver
        .instances(&Roles::saltbox(root.path()), role)
        .map_err(|reason| reason.to_string())
}

fn listed(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

#[test]
fn a_multi_roles_instances_are_the_users_list_else_the_metadatas() {
    assert_eq!(instances(None, "sonarr"), Ok(listed(&["sonarr"])));
    assert_eq!(
        instances(Some("other: 1\n"), "sonarr"),
        Ok(listed(&["sonarr"]))
    );
    assert_eq!(
        instances(Some("sonarr_instances: [sonarr, sonarr-4k]\n"), "sonarr"),
        Ok(listed(&["sonarr", "sonarr-4k"]))
    );
    assert_eq!(
        instances(Some("sonarr_instances: []\n"), "sonarr"),
        Ok(listed(&[]))
    );
    assert_eq!(
        instances(Some("sonarr_name: other\n"), "sonarr"),
        Ok(listed(&["sonarr"])),
        "Ansible's loop sets sonarr_name; the user's is ignored"
    );
}

#[test]
fn a_multi_roles_instances_sb_cant_use_are_unknown() {
    for (inventory, reason) in [
        (
            "sonarr_instances: sonarr\n",
            "`sonarr_instances` is a string, not a list",
        ),
        (
            "sonarr_instances:\n",
            "`sonarr_instances`: YAML 1.1 reads `` as something other than a string",
        ),
        (
            "sonarr_instances: [a, yes]\n",
            "`sonarr_instances[1]`: YAML 1.1 reads `yes` as something other than a string",
        ),
        (
            "sonarr_instances: [a, \"\"]\n",
            "`sonarr_instances[1]` is empty",
        ),
        (
            "sonarr_instances: [\"{{ x }}\"]\n",
            "`sonarr_instances[0]` is a template",
        ),
        (
            "sonarr_instances: [\"{% if x %}a{% endif %}\"]\n",
            "`sonarr_instances[0]` is a template",
        ),
        (
            "sonarr_instances: [\"a{# c #}\"]\n",
            "`sonarr_instances[0]` is a template",
        ),
        (
            "sonarr_instances: {a: b}\n",
            "`sonarr_instances`: it's a mapping",
        ),
    ] {
        assert_eq!(
            instances(Some(inventory), "sonarr"),
            Err(reason.to_string()),
            "{inventory}"
        );
    }
}

#[test]
fn a_single_roles_instance_is_the_users_name_else_the_metadatas() {
    assert_eq!(instances(None, "plex"), Ok(listed(&["plex"])));
    assert_eq!(
        instances(Some("plex_name: plex2\n"), "plex"),
        Ok(listed(&["plex2"]))
    );
    for (inventory, reason) in [
        ("plex_name: \"\"\n", "`plex_name` is empty"),
        ("plex_name: [a]\n", "`plex_name` is a list, not a string"),
        (
            "plex_name: 1\n",
            "`plex_name`: YAML 1.1 reads `1` as something other than a string",
        ),
        ("plex_name: \"{{ a }}\"\n", "`plex_name` is a template"),
    ] {
        assert_eq!(
            instances(Some(inventory), "plex"),
            Err(reason.to_string()),
            "{inventory}"
        );
    }
}

#[test]
fn an_unknown_inventory_or_role_makes_the_answer_unknown() {
    let reason = instances(Some("a: 1\na: 2\n"), "plex").expect_err("duplicate");
    assert!(
        reason.starts_with("the inventory isn't YAML Ansible accepts: "),
        "{reason}"
    );
    assert_eq!(
        instances(None, "radarr"),
        Err("no roles directory has role radarr".to_string())
    );
}

#[test]
fn all_yml_guards_every_answer() {
    for all_yml in [
        None,
        Some(ALL_YML.replace("\"/\"", "\"/srv\"")),
        Some(ALL_YML.replace("+ '/opt'", "+ '/data'")),
        Some(format!("{ALL_YML}server_appdata_path: /x\n")),
        Some(ALL_YML.replace("server_root_path: \"/\"\n", "")),
    ] {
        let root = saltbox(None);
        let file = root.path().join("inventories/group_vars/all.yml");
        match &all_yml {
            None => std::fs::remove_file(&file).expect("remove"),
            Some(text) => std::fs::write(&file, text).expect("write"),
        }
        let reason = Resolver::new(root.path())
            .instances(&Roles::saltbox(root.path()), "plex")
            .expect_err("guard");
        assert!(reason.starts_with("all.yml"), "{all_yml:?}: {reason}");
    }
}

#[test]
fn the_inputs_are_read_once() {
    let root = saltbox(Some("plex_name: first\n"));
    let resolver = Resolver::new(root.path());
    let roles = Roles::saltbox(root.path());
    assert_eq!(
        resolver
            .instances(&roles, "plex")
            .map_err(|r| r.to_string()),
        Ok(listed(&["first"]))
    );
    put(
        root.path(),
        "inventories/host_vars/localhost.yml",
        "plex_name: second\n",
    );
    std::fs::remove_file(root.path().join("inventories/group_vars/all.yml")).expect("remove");
    assert_eq!(
        resolver
            .instances(&roles, "plex")
            .map_err(|r| r.to_string()),
        Ok(listed(&["first"]))
    );
}
