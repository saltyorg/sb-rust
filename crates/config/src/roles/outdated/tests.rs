use super::*;

/// `all.yml`'s two lines as Saltbox has them (the resolver's guard).
const ALL_YML: &str = "---\nserver_root_path: \"/\"\n\
     server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n";

const FILE: &str = "inventories/host_vars/localhost.yml";

/// A sonarr role: multi, whose old `sonarr_paths_folder` became the role
/// key.
const SONARR: &str = "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  \
                      folder: \"{name}\"\n  location: \"{appdata}/{folder}\"\n\
                      renamed_from:\n  sonarr_role_paths_folder:\n    \
                      - {name: \"sonarr_paths_folder\"}\n";

fn put(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(path, text).expect("write");
}

/// A Saltbox root with `all.yml`, `inventory` as `localhost.yml` (its
/// appdata in the directory) and `roles` (path, text) written.
fn root(inventory: &str, roles: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("root");
    put(dir.path(), "inventories/group_vars/all.yml", ALL_YML);
    let appdata = dir.path().join("appdata");
    put(
        dir.path(),
        FILE,
        &format!(
            "server_appdata_path: \"{}\"\n{inventory}",
            appdata.display()
        ),
    );
    for (path, text) in roles {
        put(dir.path(), path, text);
    }
    dir
}

fn found(dir: &tempfile::TempDir) -> Found {
    let text = std::fs::read_to_string(dir.path().join(FILE)).expect("inventory");
    let prepared = crate::parse::prepare(FILE, &text).expect("prepared");
    check(dir.path(), None, FILE, &prepared)
}

fn issue(line: usize, path: &str, message: &str) -> Issue {
    Issue {
        file: FILE.to_string(),
        line,
        column: 1,
        path: path.to_string(),
        message: message.to_string(),
        kind: crate::issue::Kind::Rule,
    }
}

#[test]
fn old_names_are_issues_naming_the_new_key() {
    let dir = root(
        "other: 1\nsonarr_paths_folder: x\nsonarr_paths_location: /srv/x\n",
        &[("roles/sonarr/meta/saltbox_role.yml", SONARR)],
    );
    assert_eq!(
        found(&dir),
        Found {
            issues: vec![issue(
                3,
                "sonarr_paths_folder",
                "renamed to sonarr_role_paths_folder (role sonarr)"
            )],
            warnings: Vec::new(),
        },
        "sonarr_paths_location is the instance sonarr's own key, which role_var reads"
    );
}

/// An old role-level key that is now an instance's own key (whisparr's
/// case) is a valid override: no issue and no warning, whichever
/// instances are configured.
#[test]
fn an_instances_own_location_key_is_a_valid_override() {
    let role = "schema: 1\ninstances:\n  multi: [\"lumen\"]\npaths:\n  folder: \"{name}\"\n  \
                location: \"{appdata}/{folder}\"\n";
    for instances in [
        "",
        "lumen_instances: [lumen]\n",
        "lumen_instances: [lumen, lumen-b]\n",
    ] {
        let dir = root(
            &format!("{instances}lumen_paths_location: /srv/invented\n"),
            &[("roles/lumen/meta/saltbox_role.yml", role)],
        );
        assert_eq!(found(&dir), Found::default(), "{instances}");
    }
}

#[test]
fn ignored_instance_folders_are_warnings() {
    let dir = root(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_folder: x\n\
         sonarr-4k_db_paths_folder: y\nsonarr-uhd_paths_folder: z\n",
        &[("roles/sonarr/meta/saltbox_role.yml", SONARR)],
    );
    assert_eq!(
        found(&dir),
        Found {
            issues: Vec::new(),
            warnings: vec![format!(
                "{FILE}:3:1: sonarr-4k_paths_folder: Ansible ignores this key; use \
                     sonarr-4k_paths_location to move the instance 'sonarr-4k' (role sonarr)"
            ),],
        },
        "sonarr-uhd isn't configured, and sonarr-4k_db isn't an instance"
    );
}

/// An ignored instance folder in `role_var`'s underscore form is ignored
/// as well; the advice names the location key in the same form.
#[test]
fn an_ignored_folder_in_the_underscore_form_warns_too() {
    let dir = root(
        "sonarr_instances: [sonarr-4k]\nsonarr_4k_paths_folder: x\n",
        &[("roles/sonarr/meta/saltbox_role.yml", SONARR)],
    );
    assert_eq!(
        found(&dir).warnings,
        [format!(
            "{FILE}:3:1: sonarr_4k_paths_folder: Ansible ignores this key; use \
             sonarr_4k_paths_location to move the instance 'sonarr-4k' (role sonarr)"
        )]
    );
}

#[test]
fn sandboxs_roles_count_and_retired_ones_dont() {
    let renamed = |old: &str, new: &str| {
        format!(
            "schema: 1\ninstances:\n  single: \"xx\"\nrenamed_from:\n  {new}:\n    \
             - {{name: \"{old}\"}}\n"
        )
    };
    let dir = root(
        "sandboxed_old: 1\nretired_old: 2\nnested:\n  sandboxed_old: 3\n",
        &[
            (
                "appdata/sandbox/roles/sandboxed/meta/saltbox_role.yml",
                &renamed("sandboxed_old", "sandboxed_new"),
            ),
            (
                "roles_retired/retired.yml",
                &format!(
                    "{}retired: \"2027-01-10\"\n",
                    renamed("retired_old", "retired_new")
                ),
            ),
        ],
    );
    assert_eq!(
        found(&dir).issues,
        [issue(
            2,
            "sandboxed_old",
            "renamed to sandboxed_new (role sandboxed)"
        )]
    );
}

/// Saltbox's `resources/roles/` counts as the resolver reads it, beside
/// `roles/`, as Ansible's `roles_path` does.
#[test]
fn saltboxs_resources_roles_count_too() {
    let dir = root(
        "dns_old: 1\n",
        &[(
            "resources/roles/dns/meta/saltbox_role.yml",
            "schema: 1\ninstances:\n  single: \"dns\"\nrenamed_from:\n  dns_new:\n    \
             - {name: \"dns_old\"}\n",
        )],
    );
    assert_eq!(
        found(&dir).issues,
        [issue(2, "dns_old", "renamed to dns_new (role dns)")]
    );
}

/// `SB_SANDBOX_DIR`'s value, passed in, is where Sandbox's roles are
/// read; a role at the default place isn't read then.
#[test]
fn sandboxs_roles_are_read_where_the_value_passed_in_says() {
    let renamed = |old: &str, new: &str| {
        format!(
            "schema: 1\ninstances:\n  single: \"xx\"\nrenamed_from:\n  {new}:\n    \
             - {{name: \"{old}\"}}\n"
        )
    };
    let dir = root(
        "moved_old: 1\ndecoy_old: 2\n",
        &[
            (
                "elsewhere/sandbox/roles/moved/meta/saltbox_role.yml",
                &renamed("moved_old", "moved_new"),
            ),
            (
                "appdata/sandbox/roles/decoy/meta/saltbox_role.yml",
                &renamed("decoy_old", "decoy_new"),
            ),
        ],
    );
    let text = std::fs::read_to_string(dir.path().join(FILE)).expect("inventory");
    let prepared = crate::parse::prepare(FILE, &text).expect("prepared");
    let elsewhere = dir.path().join("elsewhere/sandbox");
    assert_eq!(
        check(dir.path(), Some(elsewhere.into()), FILE, &prepared).issues,
        [issue(2, "moved_old", "renamed to moved_new (role moved)")]
    );
    // Empty is unset: the default place again.
    assert_eq!(
        check(dir.path(), Some(OsString::new()), FILE, &prepared).issues,
        [issue(3, "decoy_old", "renamed to decoy_new (role decoy)")]
    );
}

#[test]
fn metadata_sb_cant_read_adds_nothing() {
    // SONARR would name both keys, were its version one sb reads.
    let dir = root(
        "sonarr_paths_folder: x\nsonarr_paths_location: /srv/x\n",
        &[(
            "roles/sonarr/meta/saltbox_role.yml",
            &SONARR.replace("schema: 1", "schema: 2"),
        )],
    );
    assert_eq!(found(&dir), Found::default());
}

/// Precedence, one finding per key: an old name over an instance's
/// ignored folder key that it also reads as.
#[test]
fn old_names_then_ignored_folders() {
    let role = "schema: 1\ninstances:\n  multi: [\"app\"]\npaths:\n  folder: \"{name}\"\n  \
                location: \"{appdata}/{folder}\"\n\
                renamed_from:\n  app_role_paths_folder:\n    - {name: \"app_x_paths_folder\"}\n";
    let dir = root(
        "app_instances: [app_db, app, app_x]\napp_db_paths_folder: a\napp_x_paths_folder: b\n",
        &[("roles/app/meta/saltbox_role.yml", role)],
    );
    let found = found(&dir);
    assert_eq!(
        found.issues,
        [issue(
            4,
            "app_x_paths_folder",
            "renamed to app_role_paths_folder (role app)"
        )]
    );
    assert_eq!(
        found.warnings,
        [format!(
            "{FILE}:3:1: app_db_paths_folder: Ansible ignores this key; use \
             app_db_paths_location to move the instance 'app_db' (role app)"
        )]
    );
}

#[test]
fn only_the_root_mappings_keys_are_read() {
    for (text, keys) in [
        (
            "a: &x 1\nb:\n  c: 2\n  d: [e, f]\ng: [h]\ni: *x\nk: *x\nl: 3\nm: [*x]\nn: 4\n",
            &["a", "b", "g", "i", "k", "l", "m", "n"][..],
        ),
        ("- a\n- b\n", &[][..]),
        ("{a: 1, 'b': 2}\n", &["a", "b"][..]),
    ] {
        let prepared = crate::parse::prepare(FILE, text).expect("prepared");
        let found: Vec<String> = top_level_keys(&prepared)
            .into_iter()
            .map(|key| key.name)
            .collect();
        assert_eq!(found, keys, "{text}");
    }
    let prepared = crate::parse::prepare(FILE, "{a: 1,\n  'b': 2}\n").expect("prepared");
    let key = |name: &str, line, column| Key {
        name: name.to_string(),
        line,
        column,
    };
    assert_eq!(
        top_level_keys(&prepared),
        [key("a", 1, 2), key("b", 2, 3)],
        "positions as written, 1-based"
    );
}

#[test]
fn appdata_from_prepared_matches_fast_and_parsed_paths() {
    for (text, expected) in [
        ("other: 1\n", "/opt"),
        ("server_appdata_path: /srv/appdata/.\n", "/srv/appdata"),
        ("server_appdata_path: relative/path\n", "/opt"),
        (
            "\"server_appdata_\\x70ath\": /srv/escaped\n",
            "/srv/escaped",
        ),
    ] {
        let prepared = crate::parse::prepare(FILE, text).expect("prepared");
        assert_eq!(
            sb_cli_core::config::appdata_from_prepared(&prepared),
            PathBuf::from(expected),
            "{text}"
        );
    }
}

#[test]
fn role_files_skips_plain_files_and_keeps_first_directory_precedence() {
    let dir = tempfile::tempdir().expect("temp dir");
    put(dir.path(), "roles/readme", "not a folder");
    put(dir.path(), "roles/alpha/meta/saltbox_role.yml", SONARR);
    put(
        dir.path(),
        "resources/roles/alpha/meta/saltbox_role.yml",
        SONARR,
    );
    put(
        dir.path(),
        "resources/roles/beta/meta/saltbox_role.yml",
        SONARR,
    );
    put(dir.path(), "target_role/meta/saltbox_role.yml", SONARR);
    std::os::unix::fs::symlink(
        dir.path().join("target_role"),
        dir.path().join("roles/gamma"),
    )
    .expect("symlink");
    let found = role_files(dir.path(), SALTBOX_DIRECTORIES);
    assert_eq!(found.len(), 3);
    assert_eq!(
        found["alpha"],
        Some(dir.path().join("roles/alpha/meta/saltbox_role.yml"))
    );
    assert_eq!(found["beta"], None);
    assert_eq!(
        found["gamma"],
        Some(dir.path().join("roles/gamma/meta/saltbox_role.yml"))
    );
}
