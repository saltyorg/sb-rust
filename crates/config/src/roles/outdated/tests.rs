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
fn ignored_instance_folders_are_warnings_and_standard_sidecar_folders_arent() {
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
        "sonarr-uhd isn't configured; db's location doesn't use its folder"
    );
}

/// A role with a sidecar in its existing shape whose location is built
/// from its folder (`postgres`, as Saltbox's database sidecars were), and
/// one in the standard layout, whose location is its parent's
/// (`redis`).
const IMMICH: &str = "schema: 1\ninstances:\n  multi: [\"immich\"]\npaths: {}\nsidecars:\n  \
                      postgres: {shape: \"existing\", folder: \"{parent.folder}\", \
                      location: \"{appdata}/{folder}/postgres\"}\n  redis: {}\n";

/// A sidecar's folder key warns only where it now moves the sidecar's
/// data: its location uses `{folder}`, and no location key pins it. The
/// key matches as the instance is written and in `role_var`'s
/// dash-to-underscore form; the advice names the location key in the
/// same form.
#[test]
fn a_sidecar_folder_key_warns_where_it_moves_the_data() {
    let dir = root(
        "immich_instances: [immich, immich-2]\nimmich_postgres_paths_folder: a\n\
         immich_redis_paths_folder: b\nimmich_2_postgres_paths_folder: c\n\
         immich-2_postgres_paths_folder: d\n",
        &[("roles/immich/meta/saltbox_role.yml", IMMICH)],
    );
    let warning = |line: usize, form: &str| {
        format!(
            "{FILE}:{line}:1: {form}_postgres_paths_folder: now moves the data path of the \
             sidecar 'postgres'; data at the old path isn't moved: set \
             {form}_postgres_paths_location to the old path to keep it (role immich)"
        )
    };
    assert_eq!(
        found(&dir).warnings,
        [
            warning(3, "immich"),
            warning(5, "immich_2"),
            warning(6, "immich-2")
        ]
    );
}

/// A location key the file sets pins the sidecar's path whatever its
/// folder: the instance's, in either form whichever form the folder key
/// has, or the role's.
#[test]
fn a_location_key_keeps_the_sidecars_path() {
    for location in [
        "immich-2_postgres_paths_location",
        "immich_2_postgres_paths_location",
        "immich_role_postgres_paths_location",
    ] {
        let dir = root(
            &format!(
                "immich_instances: [immich-2]\nimmich-2_postgres_paths_folder: a\n\
                 immich_2_postgres_paths_folder: b\n{location}: /srv/kept\n"
            ),
            &[("roles/immich/meta/saltbox_role.yml", IMMICH)],
        );
        assert_eq!(found(&dir), Found::default(), "{location}");
    }
}

/// A key set to null is one `role_var` skips: a null location key pins
/// nothing, and a null folder key moves nothing.
#[test]
fn null_keys_pin_and_move_nothing() {
    for null in ["", " ~", " null"] {
        let dir = root(
            &format!(
                "immich_instances: [immich]\nimmich_postgres_paths_folder: a\n\
                 immich_postgres_paths_location:{null}\nimmich_role_postgres_paths_location:{null}\n"
            ),
            &[("roles/immich/meta/saltbox_role.yml", IMMICH)],
        );
        assert_eq!(found(&dir).warnings.len(), 1, "{null:?}");
    }
    let dir = root(
        "immich_instances: [immich]\nimmich_postgres_paths_folder:\n",
        &[("roles/immich/meta/saltbox_role.yml", IMMICH)],
    );
    assert_eq!(found(&dir), Found::default());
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

/// Only a sidecar whose location is built from its folder counts: one
/// without data, one in the standard layout (its parent's location) and
/// one keeping its existing shape with a location of its own add none.
#[test]
fn only_sidecars_located_by_their_folder_count() {
    let role = "schema: 1\ninstances:\n  single: \"app\"\npaths: {}\nsidecars:\n  \
                db: {shape: \"existing\", folder: \"{parent.folder}\", location: \
                \"{appdata}/{folder}/db\"}\n  cache: {data: false}\n  queue: {}\n  \
                logs: {shape: \"existing\", folder: \"logs\", location: \
                \"{parent.location}/logs\"}\n";
    let dir = root(
        "app_db_paths_folder: w\napp_cache_paths_folder: x\napp_queue_paths_folder: y\n\
         app_logs_paths_folder: z\n",
        &[("roles/app/meta/saltbox_role.yml", role)],
    );
    assert_eq!(
        found(&dir).warnings,
        [format!(
            "{FILE}:2:1: app_db_paths_folder: now moves the data path of the sidecar 'db'; data \
             at the old path isn't moved: set app_db_paths_location to the old path to keep it (role app)"
        )]
    );
}

/// Precedence, one finding per key: an old name over everything, then a
/// sidecar's key over an instance's whose name it also reads as.
#[test]
fn old_names_then_sidecars_then_ignored_folders() {
    let role = "schema: 1\ninstances:\n  multi: [\"app\"]\npaths: {}\nsidecars:\n  \
                db: {shape: \"existing\", folder: \"{parent.folder}\", location: \
                \"{appdata}/{folder}/db\"}\n\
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
            "{FILE}:3:1: app_db_paths_folder: now moves the data path of the sidecar 'db'; data \
             at the old path isn't moved: set app_db_paths_location to the old path to keep it (role app)"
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
    let key = |name: &str, line, column, null| Key {
        name: name.to_string(),
        line,
        column,
        null,
    };
    assert_eq!(
        top_level_keys(&prepared),
        [key("a", 1, 2, false), key("b", 2, 3, false)],
        "positions as written, 1-based"
    );
    // YAML 1.1's nulls as Ansible loads them; a quoted or tagged string
    // isn't one, a `!!null` tag is.
    let prepared = crate::parse::prepare(
        FILE,
        "a:\nb: ~\nc: null\nd: NULL\ne: ''\nf: !!str null\ng: !!null x\nh: [x]\ni: 0\n",
    )
    .expect("prepared");
    let nulls: Vec<(String, bool)> = top_level_keys(&prepared)
        .into_iter()
        .map(|key| (key.name, key.null))
        .collect();
    assert_eq!(
        nulls,
        [
            ("a", true),
            ("b", true),
            ("c", true),
            ("d", true),
            ("e", false),
            ("f", false),
            ("g", true),
            ("h", false),
            ("i", false),
        ]
        .map(|(name, null)| (name.to_string(), null))
    );
}
