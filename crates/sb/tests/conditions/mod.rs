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
}

/// Seven entries, each message naming its fate: a folder that is there,
/// a file that isn't, a pattern that matches, one that doesn't, a path
/// that can't be checked (under a file: unknown, so shown), `not` of that
/// path (unknown still, so shown, where a path that holds would be
/// hidden), and `not` of a folder that is there.
#[must_use]
pub fn entries() -> String {
    let entry = |day: u8, message: &str, condition: &str| {
        format!(
            "- date: \"2027-02-0{day}\"\n  title: Case {day}\n  message: {message}\n  \
             conditions:\n    - {condition}\n"
        )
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
    ] {
        assert!(screen.contains(message), "{message}:\n{screen}");
    }
    for message in ["hidden-file", "hidden-nomatch", "hidden-not"] {
        assert!(!screen.contains(message), "{message}:\n{screen}");
    }
}
