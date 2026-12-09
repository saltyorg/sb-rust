use super::*;

/// `all.yml`'s two lines as Saltbox has them (the resolver's guard).
const ALL_YML: &str = "---\nserver_root_path: \"/\"\n\
     server_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n";

const FILE: &str = "inventories/host_vars/localhost.yml";

/// A sonarr role: multi, whose old `sonarr_paths_folder` became the role
/// key, and whose old `sonarr_paths_location` is now the instance form;
/// with a `db` sidecar.
const SONARR: &str = "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths: {}\n\
                      sidecars:\n  db: {}\nrenamed_from:\n  sonarr_role_paths_folder:\n    \
                      - {name: \"sonarr_paths_folder\"}\n  sonarr_role_paths_location:\n    \
                      - {name: \"sonarr_paths_location\", instance: \"sonarr\"}\n";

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
    check(dir.path(), FILE, &prepared)
}

fn issue(line: usize, path: &str, message: &str) -> Issue {
    Issue {
        file: FILE.to_string(),
        line,
        column: 1,
        path: path.to_string(),
        message: message.to_string(),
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
            issues: vec![
                issue(
                    3,
                    "sonarr_paths_folder",
                    "renamed to sonarr_role_paths_folder (role sonarr)"
                ),
                issue(
                    4,
                    "sonarr_paths_location",
                    "now sets only the instance 'sonarr'; use sonarr_role_paths_location to set \
                     every instance (role sonarr)"
                ),
            ],
            warnings: Vec::new(),
        }
    );
}

#[test]
fn ignored_instance_folders_and_sidecar_folders_are_warnings() {
    let dir = root(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_folder: x\n\
         sonarr-4k_db_paths_folder: y\nsonarr-uhd_paths_folder: z\n",
        &[("roles/sonarr/meta/saltbox_role.yml", SONARR)],
    );
    assert_eq!(
        found(&dir),
        Found {
            issues: Vec::new(),
            warnings: vec![
                format!(
                    "{FILE}:3:1: sonarr-4k_paths_folder: Ansible ignores this key; use \
                     sonarr-4k_paths_location to move the instance 'sonarr-4k' (role sonarr)"
                ),
                format!(
                    "{FILE}:4:1: sonarr-4k_db_paths_folder: now moves the folder of the sidecar 'db'; \
                     before sb 1.0 it had no effect (role sonarr)"
                ),
            ],
        },
        "sonarr-uhd isn't configured"
    );
}

#[test]
fn sandboxs_roles_count_and_retired_ones_dont() {
    let renamed = |old: &str, new: &str| {
        format!(
            "schema: 1\ninstances:\n  single: \"x\"\nrenamed_from:\n  {new}:\n    \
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

/// Only a sidecar with a folder has a folder key: one without data, or
/// one keeping its existing shape without a folder, adds none.
#[test]
fn only_sidecars_with_a_folder_count() {
    let role = "schema: 1\ninstances:\n  single: \"app\"\npaths: {}\nsidecars:\n  \
                db: {}\n  cache: {data: false}\n  logs: {shape: \"existing\", location: \
                \"{parent.location}/logs\"}\n";
    let dir = root(
        "app_db_paths_folder: x\napp_cache_paths_folder: y\napp_logs_paths_folder: z\n",
        &[("roles/app/meta/saltbox_role.yml", role)],
    );
    assert_eq!(
        found(&dir).warnings,
        [format!(
            "{FILE}:2:1: app_db_paths_folder: now moves the folder of the sidecar 'db'; before \
             sb 1.0 it had no effect (role app)"
        )]
    );
}

/// Precedence, one finding per key: an old name over everything, then a
/// sidecar's key over an instance's whose name it also reads as.
#[test]
fn old_names_then_sidecars_then_ignored_folders() {
    let role = "schema: 1\ninstances:\n  multi: [\"app\"]\npaths: {}\nsidecars:\n  db: {}\n\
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
            "{FILE}:3:1: app_db_paths_folder: now moves the folder of the sidecar 'db'; before \
             sb 1.0 it had no effect (role app)"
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
            .map(|(key, ..)| key)
            .collect();
        assert_eq!(found, keys, "{text}");
    }
    let prepared = crate::parse::prepare(FILE, "{a: 1,\n  'b': 2}\n").expect("prepared");
    assert_eq!(
        top_level_keys(&prepared),
        [("a".to_string(), 1, 2), ("b".to_string(), 2, 3)],
        "positions as written, 1-based"
    );
}
