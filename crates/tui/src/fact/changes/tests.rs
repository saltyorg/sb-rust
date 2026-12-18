use super::*;

fn setting(role: &str, copy: &str, key: &str) -> Target {
    Target::Setting(role.into(), copy.into(), key.into())
}

/// The panel lists changes in the page's order.
#[test]
fn targets_sort_as_the_page_does() {
    let mut targets = vec![
        setting("b", "b", "k"),
        Target::App("c".into()),
        setting("a", "a2", "k"),
        Target::Copy("a".into(), "a2".into()),
        Target::App("a".into()),
        setting("a", "a", "z"),
    ];
    targets.sort();
    assert_eq!(
        targets,
        [
            Target::App("a".into()),
            setting("a", "a", "z"),
            Target::Copy("a".into(), "a2".into()),
            setting("a", "a2", "k"),
            setting("b", "b", "k"),
            Target::App("c".into()),
        ]
    );
}

#[test]
fn inside_is_strict_and_by_name() {
    let app = Target::App("plex".into());
    let copy = Target::Copy("plex".into(), "plex2".into());
    assert!(copy.inside(&app));
    assert!(setting("plex", "plex2", "k").inside(&app));
    assert!(setting("plex", "plex2", "k").inside(&copy));
    assert!(!setting("plex", "plex", "k").inside(&copy));
    assert!(!setting("plexx", "plex2", "k").inside(&app));
    assert!(!app.inside(&app));
    assert!(!copy.inside(&copy));
    assert!(!app.inside(&copy));
    assert!(!Target::Copy("sonarr".into(), "plex2".into()).inside(&app));
}

#[test]
fn outer_names_the_app_and_copy_above() {
    assert_eq!(Target::App("a".into()).outer(), []);
    assert_eq!(
        Target::Copy("a".into(), "b".into()).outer(),
        [Target::App("a".into())]
    );
    assert_eq!(
        setting("a", "b", "k").outer(),
        [
            Target::App("a".into()),
            Target::Copy("a".into(), "b".into())
        ]
    );
    assert_eq!(setting("a", "b", "k").role(), "a");
}

#[test]
fn each_change_is_sb_config_s() {
    let pending = BTreeMap::from([
        (Target::App("a".into()), Pending::Delete),
        (Target::Copy("b".into(), "b2".into()), Pending::Delete),
        (setting("c", "c", "k"), Pending::Delete),
        (setting("d", "d", "k"), Pending::Set("v".into())),
    ]);
    assert_eq!(
        to_changes(&pending),
        [
            Change::DeleteRole { role: "a".into() },
            Change::Edit {
                role: "b".into(),
                edit: Edit::DeleteInstance {
                    instance: "b2".into()
                }
            },
            Change::Edit {
                role: "c".into(),
                edit: Edit::DeleteFact {
                    instance: "c".into(),
                    key: "k".into()
                }
            },
            Change::Edit {
                role: "d".into(),
                edit: Edit::Set {
                    instance: "d".into(),
                    key: "k".into(),
                    value: "v".into()
                }
            },
        ]
    );
}

#[test]
fn kinds_and_debug_never_show_a_value() {
    let set = Pending::Set("hunter2".into());
    assert_eq!(format!("{set:?}"), "Set(..)");
    assert_eq!(format!("{:?}", Pending::Delete), "Delete");
    assert_eq!(
        kind(&Target::App("a".into()), &Pending::Delete, false),
        "delete app"
    );
    assert_eq!(
        kind(
            &Target::Copy("a".into(), "b".into()),
            &Pending::Delete,
            false
        ),
        "delete copy"
    );
    assert_eq!(
        kind(&setting("a", "a", "k"), &Pending::Delete, false),
        "delete setting"
    );
    assert_eq!(kind(&setting("a", "a", "k"), &set, true), "add setting");
    assert_eq!(kind(&setting("a", "a", "k"), &set, false), "set setting");
}
