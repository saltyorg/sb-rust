//! `localhost.yml`'s values as Ansible's YAML 1.1 reads them, on invented
//! inventories.

use super::*;

fn inventory(text: &str) -> Inventory {
    Inventory::parse(text).unwrap_or_else(|reason| panic!("{reason}\n{text}"))
}

#[test]
fn plain_scalars_yaml_1_1_types_are_not_strings() {
    for value in [
        "yes",
        "No",
        "ON",
        "off",
        "TRUE",
        "~",
        "null",
        "NULL",
        "",
        "0755",
        "0b101",
        "0x1F",
        "1_000",
        "-12",
        "+3",
        "1:20",
        "1:20.5",
        "1.5",
        "1.",
        ".5",
        "-.inf",
        ".NaN",
        "1.0e+3",
        "2027-01-02",
        "2027-1-2 3:04:05",
        "2027-01-02T03:04:05.5Z",
        "2027-01-02 03:04:05 +01:00",
        "<<",
        "=",
    ] {
        assert!(!is_string(value), "{value:?} is a string to sb");
    }
    for value in [
        "sonarr",
        "sonarr-4k",
        "y",
        "n",
        "1e3",
        "0o17",
        "1.0e3",
        "08",
        "2027-01-02x",
        "nulls",
        "Yes!",
        "/opt",
        "1:60",
        "a b",
    ] {
        assert!(is_string(value), "{value:?} isn't a string to sb");
    }
}

#[test]
fn a_value_is_text_a_list_absent_or_unknown() {
    let found = inventory(
        "a: sonarr\nb: \"yes\"\nc: yes\nd: !unsafe '{{ x }}'\ne: !!str x\n\
         f: [x, 1, \"2\", [y]]\ng: {h: 1}\ni:\n",
    );
    assert_eq!(found.get("a"), Setting::Text("sonarr".into()));
    assert_eq!(found.get("b"), Setting::Text("yes".into()));
    assert_eq!(
        found.get("c"),
        Setting::Unknown("YAML 1.1 reads `yes` as something other than a string".into())
    );
    assert_eq!(found.get("d"), Setting::Text("{{ x }}".into()));
    assert_eq!(found.get("e"), Setting::Unknown("it has a tag".into()));
    assert_eq!(
        found.get("f"),
        Setting::List(vec![
            Ok("x".into()),
            Err("YAML 1.1 reads `1` as something other than a string".into()),
            Ok("2".into()),
            Err("it's a list".into()),
        ])
    );
    assert_eq!(found.get("g"), Setting::Unknown("it's a mapping".into()));
    assert_eq!(
        found.get("i"),
        Setting::Unknown("YAML 1.1 reads `` as something other than a string".into())
    );
    assert_eq!(found.get("z"), Setting::Absent);
}

#[test]
fn an_inventory_sb_cant_read_exactly_is_unknown_as_a_whole() {
    for (text, start) in [
        ("a: 1\na: 2\n", "the inventory isn't YAML Ansible accepts: "),
        ("a: [\n", "the inventory isn't YAML Ansible accepts: "),
        ("- a\n", "the inventory isn't YAML Ansible accepts: "),
    ] {
        let reason = Inventory::parse(text).expect_err(text);
        assert!(reason.starts_with(start), "{reason}");
    }
    assert_eq!(inventory("").get("a"), Setting::Absent);
}

#[test]
fn a_missing_inventory_is_an_empty_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let found = Inventory::read(&dir.path().join("localhost.yml")).expect("missing");
    assert_eq!(found.get("a"), Setting::Absent);
    let reason = Inventory::read(dir.path()).expect_err("a directory");
    assert!(
        reason.starts_with("the inventory can't be read: "),
        "{reason}"
    );
}

#[test]
fn a_deep_inventory_is_dropped_within_its_reader() {
    // Ansible accepts tens of thousands of levels; a thread's default 2 MiB stack
    // can't drop such a tree, so the reader keeps none of it.
    let text = format!("plex_name: plex2\ndeep:\n{}x\n", "- ".repeat(20_000));
    let found = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let inventory = Inventory::parse(&text).expect("deep");
            let found = inventory.get("plex_name");
            drop(inventory);
            found
        })
        .expect("thread")
        .join()
        .expect("no overflow");
    assert_eq!(found, Setting::Text("plex2".into()));
}

#[test]
fn a_merge_key_at_the_root_makes_absent_keys_unknown() {
    let found = inventory("base: &b\n  sonarr_instances: [a, b]\n<<: *b\nplex_name: p\n");
    assert_eq!(
        found.get("sonarr_instances"),
        Setting::Unknown("a merge key (`<<`) may set it".into())
    );
    assert_eq!(found.get("plex_name"), Setting::Text("p".into()));
    let quoted = inventory("\"<<\": {a: b}\n");
    assert_eq!(quoted.get("a"), Setting::Absent, "a quoted `<<` is a key");
}

#[test]
fn a_tagged_collection_is_unknown_for_its_tag() {
    let found = inventory("a: !unsafe [x]\nb: !unsafe {c: d}\n");
    assert_eq!(found.get("a"), Setting::Unknown("it has a tag".into()));
    assert_eq!(found.get("b"), Setting::Unknown("it has a tag".into()));
    let vault = inventory("a: !vault x\n");
    assert_eq!(vault.get("a"), Setting::Unknown("it has a tag".into()));
}
