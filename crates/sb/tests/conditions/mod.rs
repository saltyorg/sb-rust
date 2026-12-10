//! The announcement-conditions cases every command must decide alike
//! (the announcement-conditions spec, "Deciding an entry" and "Where it
//! applies"): one module, so `update`, `sb announcements` and `preview`
//! are tested on the same entries. A module of its own, so test binaries
//! that don't need it don't carry it.

use std::path::Path;

/// The folders and file the cases look at, under the inventory's
/// `appdata` (which `{appdata}` joins as it is, so no host path decides a
/// pattern).
pub fn write_tree(appdata: &Path) {
    std::fs::create_dir_all(appdata.join("present/app-1")).expect("present");
    std::fs::write(appdata.join("afile"), "").expect("afile");
    // The invented instance of sonarr (`INVENTORY`), with its config, and
    // the removed role's folder; radarr's folder is missing.
    std::fs::create_dir_all(appdata.join("sonarr-uhd")).expect("sonarr-uhd");
    std::fs::write(appdata.join("sonarr-uhd/config.xml"), "").expect("config.xml");
    std::fs::create_dir_all(appdata.join("delugevpn")).expect("delugevpn");
}

/// The `localhost.yml` lines the role cases need after the harness's
/// `server_appdata_path`: sonarr run as one instance of an invented name.
pub const INVENTORY: &str = "sonarr_instances:\n  - sonarr-uhd\n";

/// The roles' metadata, by path in the Saltbox checkout: sonarr and
/// radarr (multi roles), and delugevpn removed (its retired file). The
/// role `example` has none.
pub const METADATA: [(&str, &str); 3] = [
    (
        "roles/sonarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    ),
    (
        "roles/radarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"radarr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    ),
    (
        "roles_retired/delugevpn.yml",
        "schema: 1\ninstances:\n  single: \"delugevpn\"\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\nretired: \"2027-01-10\"\n",
    ),
];

/// The migration tag of the entry gated by sonarr, and of the one gated
/// by radarr (hidden, so never offered).
pub const SHOWN_TAG: &str = "sonarr_move";
pub const HIDDEN_TAG: &str = "radarr_move";

/// Twelve entries, each message naming its fate: a folder that is there,
/// a file that isn't, a pattern that matches, one that doesn't, a path
/// that can't be checked (under a file: unknown, so shown), `not` of that
/// path (unknown still, so shown, where a path that holds would be
/// hidden), and `not` of a folder that is there; then the roles: sonarr,
/// whose one instance's folder is there (with a migration), radarr,
/// whose isn't (with one too), `example`, which has no metadata (unknown,
/// so shown), the removed delugevpn, and a file in sonarr's instance.
#[must_use]
pub fn entries() -> String {
    let entry = |day: u8, message: &str, condition: &str| {
        format!(
            "- date: \"2027-02-{day:02}\"\n  title: Case {day}\n  message: {message}\n  \
             conditions:\n    - {condition}\n"
        )
    };
    let migrating = |day: u8, message: &str, condition: &str, tag: &str| {
        entry(day, message, condition)
            + &format!("  migration:\n    required: true\n    tag: {tag}\n")
    };
    [
        entry(1, "shown-folder", "folder: \"{appdata}/present\""),
        entry(2, "hidden-file", "file: \"{appdata}/present/missing.yml\""),
        entry(
            3,
            "shown-match",
            "folder_match: '{appdata}/present/app-\\d'",
        ),
        entry(
            4,
            "hidden-nomatch",
            "file_match: '{appdata}/present/.*\\.none'",
        ),
        entry(5, "shown-unknown", "folder: \"{appdata}/afile/below\""),
        entry(
            6,
            "shown-not-unknown",
            "not:\n        folder: \"{appdata}/afile/below\"",
        ),
        entry(
            7,
            "hidden-not",
            "not:\n        folder: \"{appdata}/present\"",
        ),
        migrating(8, "shown-sonarr", "role: sonarr", SHOWN_TAG),
        migrating(9, "hidden-role", "role: radarr", HIDDEN_TAG),
        entry(10, "shown-role-unknown", "role: example"),
        entry(11, "shown-role-retired", "role: delugevpn"),
        entry(12, "shown-role-file", "file: \"{role:sonarr}/config.xml\""),
    ]
    .iter()
    .fold("announcements:\n".to_string(), |text, entry| text + entry)
}

/// `screen` shows the `shown-…` messages and none of the `hidden-…` ones.
pub fn assert_decided(screen: &str) {
    for message in [
        "shown-folder",
        "shown-match",
        "shown-unknown",
        "shown-not-unknown",
        "shown-sonarr",
        "shown-role-unknown",
        "shown-role-retired",
        "shown-role-file",
    ] {
        assert!(screen.contains(message), "{message}:\n{screen}");
    }
    for message in ["hidden-file", "hidden-nomatch", "hidden-not", "hidden-role"] {
        assert!(!screen.contains(message), "{message}:\n{screen}");
    }
}

/// [`INVENTORY`] added to the Saltbox checkout's `localhost.yml` at
/// `root`, which the harness wrote.
pub fn add_inventory(root: &Path) {
    let inventory = root.join("inventories/host_vars/localhost.yml");
    let text = std::fs::read_to_string(&inventory).expect("inventory");
    std::fs::write(&inventory, text + INVENTORY).expect("inventory");
}
