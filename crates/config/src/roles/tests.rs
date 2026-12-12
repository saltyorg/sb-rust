//! The lookup order on invented checkouts (the announcement-conditions
//! spec, "Inputs", D23).

use std::fmt::Write as _;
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
fn a_role_folder_without_metadata_is_named_as_such() {
    let dir = tempfile::tempdir().expect("temp dir");
    let saltbox = dir.path().join("saltbox");
    put(&saltbox, "roles/m/tasks/main.yml", "---\n");
    let roles = Roles::saltbox(&saltbox);
    assert_eq!(
        &*roles.metadata("m").expect_err("no metadata"),
        "role m has no role metadata"
    );
    assert_eq!(
        &*roles.metadata("z").expect_err("nowhere"),
        "no roles directory has role z"
    );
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
        ("sonarr_instances:\n", "`sonarr_instances` is null"),
        (
            "sonarr_instances: [sonarr, yes]\n",
            "`sonarr_instances[1]`: YAML 1.1 reads it as something other than a string",
        ),
        (
            "sonarr_instances: [sonarr, \"\"]\n",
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
            "`sonarr_instances` is a mapping, not a list",
        ),
        (
            "sonarr_instances: [\"a/../../../root\"]\n",
            "`sonarr_instances[0]` isn't a name Docker accepts",
        ),
        (
            "sonarr_instances: [\"x\"]\n",
            "`sonarr_instances[0]` isn't a name Docker accepts",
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
        instances(Some("plex_name: !unsafe \"{{ a }}\"\n"), "plex"),
        Err("`plex_name` isn't a name Docker accepts".to_string()),
        "Ansible uses `!unsafe` text as written, which no container can be named"
    );
    assert_eq!(
        instances(Some("plex_name: plex2\n"), "plex"),
        Ok(listed(&["plex2"]))
    );
    for (inventory, reason) in [
        ("plex_name: \"\"\n", "`plex_name` is empty"),
        ("plex_name: [a]\n", "`plex_name` is a list, not a string"),
        (
            "plex_name: 1\n",
            "`plex_name`: YAML 1.1 reads it as something other than a string",
        ),
        ("plex_name: \"{{ a }}\"\n", "`plex_name` is a template"),
        ("plex_name:\n", "`plex_name` is null"),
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

/// A Saltbox checkout with `all.yml`, the inventory `inventory`, and each
/// of `roles` (its name and its metadata file's text).
fn checkout(inventory: &str, roles: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    put(dir.path(), "inventories/group_vars/all.yml", ALL_YML);
    put(dir.path(), "inventories/host_vars/localhost.yml", inventory);
    for (role, text) in roles {
        put(
            dir.path(),
            &format!("roles/{role}/meta/saltbox_role.yml"),
            text,
        );
    }
    dir
}

/// A multi role with the standard paths and the default instance `role`.
fn multi(role: &str) -> String {
    format!(
        "schema: 1\ninstances:\n  multi: [\"{role}\"]\npaths:\n  folder: \"{{name}}\"\n  \
         location: \"{{appdata}}/{{folder}}\"\n"
    )
}

/// Role `role`'s instance `instance`'s location, as text.
fn locate(
    inventory: &str,
    roles: &[(&str, &str)],
    role: &str,
    instance: &str,
) -> Result<String, String> {
    let root = checkout(inventory, roles);
    Resolver::new(root.path())
        .location(&Roles::saltbox(root.path()), role, instance)
        .map(|path| path.display().to_string())
        .map_err(|reason| reason.to_string())
}

#[test]
fn a_location_defaults_to_the_metadatas_templates() {
    let sonarr = [("sonarr", multi("sonarr"))];
    let roles: Vec<(&str, &str)> = sonarr.iter().map(|(r, t)| (*r, t.as_str())).collect();
    assert_eq!(
        locate("", &roles, "sonarr", "sonarr"),
        Ok("/opt/sonarr".into())
    );
    assert_eq!(
        locate("", &roles, "sonarr", "sonarr-4k"),
        Ok("/opt/sonarr-4k".into())
    );
    assert_eq!(
        locate(
            "server_appdata_path: /srv/appdata/\n",
            &roles,
            "sonarr",
            "sonarr"
        ),
        Ok("/srv/appdata/sonarr".into())
    );
    assert_eq!(
        locate(
            "sonarr_role_paths_folder: media\n",
            &roles,
            "sonarr",
            "sonarr-4k"
        ),
        Ok("/opt/media".into()),
        "{{folder}} is the role's folder for every instance"
    );
    assert_eq!(
        locate("sonarr-4k_paths_folder: x\n", &roles, "sonarr", "sonarr-4k"),
        Ok("/opt/sonarr-4k".into()),
        "role_var reads no per-instance folder"
    );
    let custom = "schema: 1\ninstances:\n  multi: [\"a1\"]\npaths:\n  \
                  folder: \"{name}/cfg\"\n  location: \"{appdata}/apps/{folder}\"\n";
    assert_eq!(
        locate("", &[("a", custom)], "a", "a2"),
        Ok("/opt/apps/a2/cfg".into())
    );
}

#[test]
fn a_location_follows_role_vars_key_order() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let keys = "sonarr-4k_paths_location: /a\nsonarr_4k_paths_location: /b\n\
                sonarr_role_paths_location: /c\n";
    assert_eq!(locate(keys, &roles, "sonarr", "sonarr-4k"), Ok("/a".into()));
    let keys = "sonarr-4k_paths_location: ~\nsonarr_4k_paths_location: /b\n\
                sonarr_role_paths_location: /c\n";
    assert_eq!(
        locate(keys, &roles, "sonarr", "sonarr-4k"),
        Ok("/b".into()),
        "a null is passed over"
    );
    let keys = "sonarr_4k_paths_location:\nsonarr_role_paths_location: /c\n";
    assert_eq!(locate(keys, &roles, "sonarr", "sonarr-4k"), Ok("/c".into()));
    assert_eq!(
        locate(
            "sonarr_role_paths_location: ~\n",
            &roles,
            "sonarr",
            "sonarr"
        ),
        Err("`sonarr_role_paths_location` is null".into()),
        "role_var passes over it and fails: the metadata's value is that key's"
    );
    assert_eq!(
        locate("sonarr-4k_paths_location: /a\n", &roles, "sonarr", "sonarr"),
        Ok("/opt/sonarr".into()),
        "another instance's key"
    );
    assert_eq!(
        locate("sonarr_paths_location: /d\n", &roles, "sonarr", "sonarr"),
        Ok("/d".into())
    );
}

#[test]
fn users_values_are_text_and_bare_variables() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    for (inventory, location) in [
        (
            "server_appdata_path: \"{{ base }}/appdata\"\nbase: /mnt\n",
            "/mnt/appdata/sonarr-4k",
        ),
        (
            "sonarr_role_paths_folder: \"{{ sonarr_name }}-data\"\n",
            "/opt/sonarr-4k-data",
        ),
        (
            "sonarr_role_paths_location: \"{{ server_appdata_path }}/x/{{ sonarr_role_paths_folder }}\"\n",
            "/opt/x/sonarr-4k",
        ),
        (
            "sonarr_role_paths_location: \"{{ loc }}\"\nloc: \"{{ deeper }}\"\ndeeper: /z\n",
            "/z",
        ),
        (
            "sonarr_role_paths_location: !unsafe \"/u/{{ x }}\"\n",
            "/u/{{ x }}",
        ),
    ] {
        assert_eq!(
            locate(inventory, &roles, "sonarr", "sonarr-4k"),
            Ok(location.to_string()),
            "{inventory}"
        );
    }
}

#[test]
fn users_values_sb_cant_read_exactly_are_unknown() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    for (inventory, reason) in [
        (
            "sonarr_role_paths_location: \"{{ nope }}\"\n",
            "`nope` isn't set in localhost.yml or Saltbox's config files",
        ),
        (
            "sonarr_role_paths_location: \"{{ a }}\"\na: \"{{ b }}\"\nb: \"{{ a }}\"\n",
            "`a` refers to itself",
        ),
        (
            "sonarr_role_paths_folder: \"{{ sonarr_role_paths_folder }}\"\n",
            "`sonarr_role_paths_folder` refers to itself",
        ),
        (
            "sonarr_role_paths_location: \"{{ n }}\"\nn: 1\n",
            "`n`: YAML 1.1 reads it as something other than a string",
        ),
        (
            "sonarr_role_paths_location: \"{{ n }}\"\nn:\n",
            "`n` is null",
        ),
        (
            "sonarr_role_paths_location: \"{{ n }}\"\nn: [a]\n",
            "`n` is a list",
        ),
        (
            "sonarr_role_paths_location: \"{{ x | lower }}\"\n",
            "`sonarr_role_paths_location`: a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "server_appdata_path: \"{% if a %}/a{% endif %}\"\n",
            "`server_appdata_path`: `{%` and `{#` aren't read",
        ),
        (
            "sonarr_role_paths_location: rel/x\n",
            "the location isn't an absolute path without `..` or control characters",
        ),
        (
            "sonarr_role_paths_location: \"\"\n",
            "the location isn't an absolute path without `..` or control characters",
        ),
        ("server_appdata_path:\n", "`server_appdata_path` is null"),
        (
            "sonarr_role_paths_folder: [a]\n",
            "`sonarr_role_paths_folder` is a list",
        ),
        (
            "sonarr_role_paths_location: yes\n",
            "`sonarr_role_paths_location`: YAML 1.1 reads it as something other than a string",
        ),
    ] {
        assert_eq!(
            locate(inventory, &roles, "sonarr", "sonarr-4k"),
            Err(reason.to_string()),
            "{inventory}"
        );
    }
}

#[test]
fn shared_with_uses_the_other_roles_location_for_its_name() {
    let fireflyiii = "schema: 1\ninstances:\n  single: \"fireflyiii\"\npaths:\n  folder: \"{name}\"\n  \
                      location: \"{appdata}/{folder}\"\n";
    let importer = "schema: 1\ninstances:\n  single: \"fireflyiii_importer\"\n\
                    paths:\n  shared_with: \"fireflyiii\"\n";
    let roles = [
        ("fireflyiii", fireflyiii),
        ("fireflyiii_importer", importer),
    ];
    let at = |inventory: &str| {
        locate(
            inventory,
            &roles,
            "fireflyiii_importer",
            "fireflyiii_importer",
        )
    };
    assert_eq!(at(""), Ok("/opt/fireflyiii".into()));
    assert_eq!(at("fireflyiii_name: ff\n"), Ok("/opt/ff".into()));
    assert_eq!(
        at("ff_paths_location: /f\nfireflyiii_name: ff\n"),
        Ok("/f".into())
    );
    assert_eq!(at("fireflyiii_role_paths_location: /x\n"), Ok("/x".into()));
    assert_eq!(
        at("fireflyiii_role_paths_location: /x\nfireflyiii_importer_role_paths_location: /y\n"),
        Ok("/y".into()),
        "the role's own keys come first"
    );
    let multi_owner = multi("fireflyiii");
    let roles = [
        ("fireflyiii", multi_owner.as_str()),
        ("fireflyiii_importer", importer),
    ];
    assert_eq!(
        locate("", &roles, "fireflyiii_importer", "fireflyiii_importer"),
        Err("`shared_with` role fireflyiii isn't a single role".into())
    );
    let chained =
        "schema: 1\ninstances:\n  single: \"fireflyiii\"\npaths:\n  shared_with: \"other\"\n";
    let roles = [("fireflyiii", chained), ("fireflyiii_importer", importer)];
    assert_eq!(
        locate("", &roles, "fireflyiii_importer", "fireflyiii_importer"),
        Err("`shared_with` role fireflyiii shares another role's folder".into())
    );
}

#[test]
fn a_role_without_paths_has_no_location() {
    let plex = "schema: 1\ninstances:\n  single: \"plex\"\n";
    assert_eq!(
        locate("", &[("plex", plex)], "plex", "plex"),
        Err("role plex has no appdata folder".into())
    );
    assert_eq!(
        locate(
            "plex_role_paths_location: /p\n",
            &[("plex", plex)],
            "plex",
            "plex"
        ),
        Ok("/p".into()),
        "role_var reads the user's key all the same"
    );
}

#[test]
fn whisparrs_old_location_key_moves_only_its_instance() {
    let whisparr = "schema: 1\ninstances:\n  multi: [\"whisparr\"]\npaths:\n  folder: \"{name}\"\n  \
                    location: \"{appdata}/{folder}\"\n";
    let roles = [("whisparr", whisparr)];
    let inventory = "whisparr_paths_location: /w\nwhisparr_instances: [whisparr, whisparr-b]\n";
    assert_eq!(
        locate(inventory, &roles, "whisparr", "whisparr"),
        Ok("/w".into())
    );
    assert_eq!(
        locate(inventory, &roles, "whisparr", "whisparr-b"),
        Ok("/opt/whisparr-b".into())
    );
}

#[test]
fn appdata_is_the_users_value_else_opt() {
    let appdata = |inventory: &str| {
        let root = checkout(inventory, &[]);
        Resolver::new(root.path())
            .appdata()
            .map(|path| path.display().to_string())
            .map_err(|reason| reason.to_string())
    };
    assert_eq!(appdata(""), Ok("/opt".into()));
    assert_eq!(
        appdata("server_appdata_path: /srv//a/\n"),
        Ok("/srv/a".into())
    );
    assert_eq!(
        appdata("server_appdata_path: \"{{ b }}/a\"\nb: /mnt\n"),
        Ok("/mnt/a".into())
    );
    assert_eq!(
        appdata("server_appdata_path: a\n"),
        Err(
            "`server_appdata_path` isn't an absolute path without `..` or control characters"
                .into()
        )
    );
}

#[test]
fn evaluation_is_bounded() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    // A chain longer than the nesting limit.
    let mut chain = String::from("sonarr_role_paths_location: \"{{ k0 }}\"\n");
    for index in 0..100 {
        writeln!(chain, "k{index}: \"{{{{ k{} }}}}\"", index + 1).expect("a String takes any text");
    }
    chain.push_str("k100: /end\n");
    assert_eq!(
        locate(&chain, &roles, "sonarr", "sonarr-4k"),
        Err(format!("references nest deeper than {MAX_NESTING}"))
    );
    // Each level doubles the value.
    let mut doubling = String::from("sonarr_role_paths_location: \"/{{ d0 }}\"\n");
    for index in 0..30 {
        writeln!(
            doubling,
            "d{index}: \"{{{{ d{0} }}}}{{{{ d{0} }}}}\"",
            index + 1
        )
        .expect("a String takes any text");
    }
    doubling.push_str("d30: \"\"\n");
    assert_eq!(
        locate(&doubling, &roles, "sonarr", "sonarr-4k"),
        Err(format!("a value takes more than {MAX_STEPS} references"))
    );
    let mut long = String::from("sonarr_role_paths_location: \"/{{ l0 }}\"\n");
    for index in 0..4 {
        writeln!(
            long,
            "l{index}: \"{{{{ l{0} }}}}{{{{ l{0} }}}}\"",
            index + 1
        )
        .expect("a String takes any text");
    }
    writeln!(long, "l4: {}", "x".repeat(300)).expect("a String takes any text");
    assert_eq!(
        locate(&long, &roles, "sonarr", "sonarr-4k"),
        Err(format!("a value is longer than {MAX_VALUE} bytes"))
    );
}

/// A location key that follows `count` references in all, each to the
/// empty `e` or to `f`, which holds nine of them.
fn references(count: usize) -> String {
    format!(
        "sonarr_role_paths_location: \"/x{}{}\"\nf: \"{}\"\ne: \"\"\n",
        "{{f}}".repeat(count / 10),
        "{{e}}".repeat(count % 10),
        "{{e}}".repeat(9)
    )
}

/// A location key nesting `depth` references, ending in `/end`.
fn nested(depth: usize) -> String {
    let mut text = String::from("sonarr_role_paths_location: \"{{ k1 }}\"\n");
    for index in 1..depth {
        writeln!(text, "k{index}: \"{{{{ k{} }}}}\"", index + 1).expect("a String takes any text");
    }
    writeln!(text, "k{depth}: /end").expect("a String takes any text");
    text
}

#[test]
fn the_limits_are_inclusive() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let at = |inventory: &str| locate(inventory, &roles, "sonarr", "sonarr-4k");
    assert_eq!(at(&nested(MAX_NESTING)), Ok("/end".into()));
    assert_eq!(
        at(&nested(MAX_NESTING + 1)),
        Err(format!("references nest deeper than {MAX_NESTING}"))
    );
    assert_eq!(at(&references(MAX_STEPS)), Ok("/x".into()));
    assert_eq!(
        at(&references(MAX_STEPS + 1)),
        Err(format!("a value takes more than {MAX_STEPS} references"))
    );
    let long = |length: usize| {
        format!(
            "sonarr_role_paths_location: \"/{{{{ l }}}}\"\nl: {}\n",
            "x".repeat(length - 1)
        )
    };
    assert_eq!(at(&long(MAX_VALUE)).map(|path| path.len()), Ok(MAX_VALUE));
    assert_eq!(
        at(&long(MAX_VALUE + 1)),
        Err(format!("a value is longer than {MAX_VALUE} bytes"))
    );
    let appdata = format!("server_appdata_path: /{}\n", "a".repeat(MAX_VALUE - 1));
    assert_eq!(
        at(&appdata),
        Err(format!("a value is longer than {MAX_VALUE} bytes")),
        "the metadata's template is capped too"
    );
}

#[test]
fn the_instance_loop_outranks_the_inventorys_name() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    assert_eq!(
        locate(
            "sonarr_name: other\nsonarr_role_paths_folder: \"{{ sonarr_name }}-data\"\n",
            &roles,
            "sonarr",
            "sonarr-4k"
        ),
        Ok("/opt/sonarr-4k-data".into())
    );
}

#[test]
fn server_root_path_makes_the_default_appdata_unknown() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    assert_eq!(
        locate("server_root_path: /mnt\n", &roles, "sonarr", "sonarr"),
        Err("`server_root_path` is set, which moves `server_appdata_path`'s default".into())
    );
    assert_eq!(
        locate(
            "server_root_path: /mnt\nserver_appdata_path: /a\n",
            &roles,
            "sonarr",
            "sonarr"
        ),
        Ok("/a/sonarr".into())
    );
}

/// Instance `sonarr` of `sonarr`'s location in the checkout at `root`.
fn located(root: &Path) -> Result<String, String> {
    Resolver::new(root)
        .location(&Roles::saltbox(root), "sonarr", "sonarr")
        .map(|path| path.display().to_string())
        .map_err(|reason| reason.to_string())
}

#[test]
fn saltboxs_config_files_outrank_localhost() {
    let text = multi("sonarr");
    let roles: Vec<(&str, &str)> = vec![("sonarr", text.as_str())];
    let root = checkout(
        "sonarr_role_paths_location: \"{{ downloads }}/x\"\ndownloads: /d\n",
        &roles,
    );
    put(
        root.path(),
        "defaults/settings.yml.default",
        "downloads: /shipped\n",
    );
    assert_eq!(
        located(root.path()),
        Ok("/shipped/x".into()),
        "a shipped default"
    );
    put(root.path(), "settings.yml", "shell: bash\n");
    assert_eq!(
        located(root.path()),
        Ok("/d/x".into()),
        "the user's file replaces the shipped one"
    );
    put(
        root.path(),
        "settings.yml",
        "downloads: \"{{ base }}/dl\"\nbase: /b\n",
    );
    assert_eq!(
        located(root.path()),
        Ok("/b/dl/x".into()),
        "templated as Ansible does"
    );
    put(root.path(), "adv_settings.yml", "downloads: /later\n");
    assert_eq!(
        located(root.path()),
        Ok("/later/x".into()),
        "a later file wins"
    );
    put(root.path(), "providers.yml", "");
    put(root.path(), "hetzner_vlan.yml", "# nothing yet\n---\n");
    assert_eq!(
        located(root.path()),
        Ok("/later/x".into()),
        "empty files add nothing"
    );
    put(
        root.path(),
        "adv_settings.yml",
        "sonarr_role_paths_location: /c\n",
    );
    assert_eq!(
        located(root.path()),
        Ok("/c".into()),
        "a key the resolver reads directly"
    );
}

#[test]
fn config_files_sb_cant_read_make_answers_unknown() {
    let text = multi("sonarr");
    let roles: Vec<(&str, &str)> = vec![("sonarr", text.as_str())];
    let root = checkout("", &roles);
    put(
        root.path(),
        "defaults/settings.yml.default",
        "downloads: /shipped\n",
    );
    std::fs::create_dir_all(root.path().join("settings.yml")).expect("dir");
    assert_eq!(
        located(root.path()),
        Ok("/opt/sonarr".into()),
        "a folder named settings.yml is passed over, as `os.path.isfile` passes it"
    );
    put(root.path(), "adv_settings.yml", "a: 1\na: 2\n");
    let reason = located(root.path()).expect_err("unreadable");
    assert!(
        reason.starts_with("Saltbox's config file adv_settings.yml isn't YAML Ansible accepts: "),
        "{reason}"
    );
    put(root.path(), "adv_settings.yml", "- a: 1\n");
    assert!(
        located(root.path()).is_err(),
        "a list of mappings isn't read"
    );
    put(root.path(), "adv_settings.yml", "base: &b {x: 1}\n<<: *b\n");
    assert_eq!(
        located(root.path()),
        Err("Saltbox's config file adv_settings.yml uses a merge key".into())
    );
    std::fs::remove_file(root.path().join("adv_settings.yml")).expect("remove");
    put(
        root.path(),
        "defaults/backup_config.yml.default",
        "a: 1\na: 2\n",
    );
    let reason = located(root.path()).expect_err("unreadable");
    assert!(
        reason.starts_with("Saltbox's config file backup_config.yml.default isn't "),
        "{reason}"
    );
}

#[test]
fn references_follow_keys_into_mappings() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let at = |inventory: &str| locate(inventory, &roles, "sonarr", "sonarr");
    let user = "user:\n  name: alice\n  sub: {deep: \"/{{ user.name }}/d\", items: i}\n";
    for (location, answer) in [
        ("/home/{{ user.name }}/x", Ok("/home/alice/x")),
        ("/home/{{ user['name'] }}", Ok("/home/alice")),
        ("{{ user.sub.deep }}", Ok("/alice/d")),
        ("/{{ user.sub['items'] }}", Ok("/i")),
        (
            "/{{ user.nope }}",
            Err("`user.nope` isn't set in localhost.yml or Saltbox's config files"),
        ),
        ("/{{ user }}", Err("`user` is a mapping")),
        ("/{{ user.name.x }}", Err("`user.name` isn't a mapping")),
    ] {
        assert_eq!(
            at(&format!(
                "{user}sonarr_role_paths_location: \"{location}\"\n"
            )),
            answer.map(String::from).map_err(String::from),
            "{location}"
        );
    }
    assert_eq!(
        at("user: {<<: {a: b}, c: d}\nsonarr_role_paths_location: \"/{{ user.a }}\"\n"),
        Err("`user.a`: a merge key (`<<`) may set it".into())
    );
    assert_eq!(
        at("a: {b: \"{{ a.c }}\", c: \"/{{ a.b }}\"}\nsonarr_role_paths_location: \"{{ a.c }}\"\n"),
        Err("`a.c` refers to itself".into())
    );
}

#[test]
fn the_config_files_replace_a_whole_mapping() {
    let text = multi("sonarr");
    let roles: Vec<(&str, &str)> = vec![("sonarr", text.as_str())];
    let root = checkout(
        "user: {name: alice, extra: e}\nsonarr_role_paths_location: \"/home/{{ user.name }}\"\n",
        &roles,
    );
    put(root.path(), "accounts.yml", "user: {name: bob}\n");
    assert_eq!(located(root.path()), Ok("/home/bob".into()));
    put(
        root.path(),
        "inventories/host_vars/localhost.yml",
        "user: {name: alice, extra: e}\nsonarr_role_paths_location: \"/{{ user.extra }}\"\n",
    );
    assert_eq!(
        located(root.path()),
        Err("`user.extra` isn't set in localhost.yml or Saltbox's config files".into()),
        "hash_behaviour replace: localhost.yml's mapping doesn't show through"
    );
}

#[test]
fn keys_yaml_reads_as_something_else_name_nothing() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let at = |inventory: &str| locate(inventory, &roles, "sonarr", "sonarr");
    assert_eq!(
        at("yes: v\nsonarr_role_paths_location: \"/k/{{ yes }}\"\n"),
        Err("`yes` isn't set in localhost.yml or Saltbox's config files".into()),
        "Ansible's key is the bool true"
    );
    assert_eq!(
        at("\"yes\": v\nsonarr_role_paths_location: \"/k/{{ yes }}\"\n"),
        Ok("/k/v".into())
    );
    assert_eq!(
        at("!!str server_appdata_path: /x\n"),
        Err("`sonarr_paths_location`: a key sb can't read may set it".into()),
        "a tagged key may be any name, the first the location asks for among them"
    );
}

#[test]
fn locations_must_be_clean_absolute_paths() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let at = |inventory: &str| locate(inventory, &roles, "sonarr", "sonarr");
    for value in [
        "\"x/y\"",
        "\"/opt/../etc\"",
        "\"/a\\0b\"",
        "\"/a\\e[31mred\"",
        "\"/a/\\u202Eb\"",
    ] {
        assert_eq!(
            at(&format!("sonarr_role_paths_location: {value}\n")),
            Err("the location isn't an absolute path without `..` or control characters".into()),
            "{value}"
        );
    }
    assert_eq!(
        at("sonarr_role_paths_location: /a/./b//c/\n"),
        Ok("/a/b/c".into())
    );
    assert_eq!(
        at("server_appdata_path: srv\n"),
        Err("the location isn't an absolute path without `..` or control characters".into())
    );
}

#[test]
fn unsafe_values_are_capped_too() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    assert_eq!(
        locate(
            &format!(
                "sonarr_role_paths_location: !unsafe \"/{}\"\n",
                "a".repeat(MAX_VALUE)
            ),
            &roles,
            "sonarr",
            "sonarr"
        ),
        Err(format!(
            "`sonarr_role_paths_location`: it's longer than {MAX_VALUE} bytes"
        ))
    );
}

#[test]
fn mappings_nest_at_most_16_deep() {
    let text = multi("sonarr");
    let roles = [("sonarr", text.as_str())];
    let nested = |depth: usize| {
        let keys = (0..depth)
            .map(|level| format!("k{level}"))
            .collect::<Vec<_>>();
        let mut value = String::from("/end");
        for key in keys.iter().rev() {
            value = format!("{{{key}: {value}}}");
        }
        format!(
            "a: {value}\nsonarr_role_paths_location: \"{{{{ a.{} }}}}\"\n",
            keys.join(".")
        )
    };
    assert_eq!(
        locate(&nested(15), &roles, "sonarr", "sonarr"),
        Ok("/end".into())
    );
    assert_eq!(
        locate(&nested(16), &roles, "sonarr", "sonarr"),
        Err(
            "`a.k0.k1.k2.k3.k4.k5.k6.k7.k8.k9.k10.k11.k12.k13.k14.k15`: mappings nest deeper than 16"
                .into()
        )
    );
}

/// The Docker-name check by hand answers as regex's match of Docker's
/// pattern, on every text of up to four of the characters that matter
/// (30,941 of them) and on a few longer names.
#[test]
fn the_docker_name_check_is_dockers_pattern() {
    let pattern = regex::Regex::new("^[A-Za-z0-9][A-Za-z0-9_.-]+$").expect("compiles");
    let parts = [
        "a", "Z", "0", "9", ".", "_", "-", " ", "\n", "é", "/", "+", "\0",
    ];
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..4 {
        last = last
            .iter()
            .flat_map(|text| parts.iter().map(move |part| format!("{text}{part}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    assert_eq!(texts.len(), 30_941);
    texts.extend(
        [
            "sonarr",
            "sonarr-4k",
            "radarr_2.uhd",
            "A-1_c",
            "-sonarr",
            ".sonarr",
            "sonarr ",
            "sonarr\u{2212}4k",
        ]
        .map(String::from),
    );
    for text in &texts {
        assert_eq!(
            super::is_docker_name(text),
            pattern.is_match(text),
            "{text:?}"
        );
    }
}

/// Docker's container-name rule, as the inventory's names and the role
/// metadata's are checked: two characters at least, an ASCII letter or
/// digit first, then those or `_`, `.` and `-`.
#[test]
fn docker_names_are_two_characters_at_least_of_dockers_classes() {
    for name in ["ab", "a1", "9z", "a.b_c-d", "sonarr-4k"] {
        assert!(super::is_docker_name(name), "{name}");
    }
    for name in ["", "a", "-a", ".a", "_a", "a b", "a/b", "é1", "aé"] {
        assert!(!super::is_docker_name(name), "{name}");
    }
}
