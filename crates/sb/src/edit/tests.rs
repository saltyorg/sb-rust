use super::*;

fn chosen(visual: Option<&str>, editor: Option<&str>) -> Option<Editor> {
    chosen_editor(visual.map(OsStr::new), editor.map(OsStr::new)).expect("valid")
}

fn editor(program: &str, args: &[&str]) -> Editor {
    Editor {
        program: program.to_string(),
        args: args.iter().map(ToString::to_string).collect(),
    }
}

/// After a failed validation: the pointer once, then the `sb edit`
/// lines for the files with issues; neither when there is nothing to
/// say. validate-config's files map to the subcommand that opens each.
#[test]
fn the_closing_lines_point_once_and_name_the_fix() {
    let plain = sb_cli_core::theme::Theme::plain();
    let pointer = Some("/var/log/sb/sb.log (run 1a2b)");
    assert_eq!(
        closing(pointer, &[File::Accounts, File::Settings], &plain),
        "details: /var/log/sb/sb.log (run 1a2b)\nFix with: sb edit accounts, sb edit settings\n"
    );
    assert_eq!(
        closing(None, &[File::Inventory], &plain),
        "Fix with: sb edit inventory\n"
    );
    assert_eq!(
        closing(pointer, &[], &plain),
        "details: /var/log/sb/sb.log (run 1a2b)\n"
    );
    assert_eq!(closing(None, &[], &plain), "");
    let checked: Vec<Option<File>> = run::FILES.iter().map(|f| File::of_path(f.path)).collect();
    assert_eq!(
        checked,
        [
            Some(File::Accounts),
            Some(File::AdvSettings),
            Some(File::BackupConfig),
            Some(File::HetznerVlan),
            Some(File::Providers),
            Some(File::Settings),
            Some(File::Motd),
            Some(File::Inventory),
        ]
    );
}

/// sb-go's `edit_test.go` cases: `VISUAL` before `EDITOR`, blank values
/// skipped, quotes and backslashes as a shell reads them, no
/// expansion.
#[test]
fn the_editor_is_chosen_as_sb_go_chooses_it() {
    assert_eq!(chosen(Some("vim"), Some("nano")), Some(editor("vim", &[])));
    assert_eq!(chosen(None, Some("nano")), Some(editor("nano", &[])));
    assert_eq!(chosen(Some(""), Some("nano")), Some(editor("nano", &[])));
    assert_eq!(chosen(Some(" \t"), Some("nano")), Some(editor("nano", &[])));
    assert_eq!(chosen(None, None), None);
    assert_eq!(chosen(Some(""), Some("")), None);
    assert_eq!(
        chosen(Some(r#"code --wait "my dir/x" a\ b '$HOME' ~"#), None),
        Some(editor("code", &["--wait", "my dir/x", "a b", "$HOME", "~"]))
    );
}

/// A value that doesn't split, or names no program, is refused by the
/// variable's name, never echoing the value.
#[test]
fn an_invalid_variable_is_named_not_echoed() {
    let invalid = |visual: Option<&OsStr>, editor: Option<&OsStr>| {
        chosen_editor(visual, editor)
            .expect_err("invalid")
            .to_string()
    };
    assert_eq!(
        invalid(Some(OsStr::new("vim \"secret-token")), None),
        "invalid VISUAL environment variable"
    );
    assert_eq!(
        invalid(None, Some(OsStr::new("'' -x"))),
        "invalid EDITOR environment variable"
    );
    assert_eq!(
        invalid(None, Some(OsStr::new("vim\\"))),
        "invalid EDITOR environment variable"
    );
    assert_eq!(
        invalid(
            Some(std::os::unix::ffi::OsStrExt::from_bytes(b"vi\xff")),
            None
        ),
        "invalid VISUAL environment variable"
    );
}

/// The picker's titles and order are sb-go's.
#[test]
fn the_picker_lists_sb_go_s_titles_in_its_order() {
    let listed: Vec<_> = File::ALL.iter().map(|f| (f.title(), f.shown())).collect();
    assert_eq!(
        listed,
        [
            ("Accounts", "accounts.yml"),
            ("Settings", "settings.yml"),
            ("Advanced Settings", "adv_settings.yml"),
            ("Backup Settings", "backup_config.yml"),
            ("Hetzner VLAN Settings", "hetzner_vlan.yml"),
            ("Inventory Settings", "localhost.yml"),
            ("Motd Settings", "motd.yml"),
            ("Providers", "providers.yml"),
        ]
    );
}

/// The picker lists every file always but motd.yml, which it lists
/// only when something is at its path.
#[test]
fn the_picker_leaves_out_a_missing_motd() {
    let root = tempfile::tempdir().expect("root");
    let always: Vec<File> = File::ALL.into_iter().filter(|f| *f != File::Motd).collect();
    assert_eq!(pickable(root.path()), always);
    std::os::unix::fs::symlink("gone", root.path().join("motd.yml")).expect("link");
    assert_eq!(pickable(root.path()), File::ALL);
}

#[test]
fn each_file_has_its_shown_name_and_path() {
    let root = Path::new("/srv/x");
    assert_eq!(File::Accounts.path(root), root.join("accounts.yml"));
    assert_eq!(File::AdvSettings.shown(), "adv_settings.yml");
    assert_eq!(File::Inventory.shown(), "localhost.yml");
    assert_eq!(
        File::Inventory.path(root),
        root.join("inventories/host_vars/localhost.yml")
    );
}

/// Each file is checked as validate-config checks the file at its
/// path.
#[test]
fn each_file_is_checked_as_validate_config_checks_it() {
    let root = Path::new("/saltbox");
    for file in File::ALL {
        assert_eq!(
            root.join(file.checked_as().path),
            file.path(root),
            "{file:?}"
        );
    }
    assert_eq!(File::Motd.checked_as().schema, Some("motd.schema.yml"));
    assert_eq!(
        File::Providers.checked_as().schema,
        Some("providers.schema.yml")
    );
    assert_eq!(
        File::HetznerVlan.checked_as().default,
        Some("defaults/hetzner_vlan.yml.default")
    );
}

/// `changed` compares bytes; a file that couldn't be read is unknown.
#[test]
fn changed_compares_the_bytes() {
    assert_eq!(changed(Some("a"), Some("a")), "no");
    assert_eq!(changed(Some("a"), Some("b")), "yes");
    assert_eq!(changed(None, Some("a")), "unknown");
    assert_eq!(changed(Some("a"), None), "unknown");
}

/// The target checks name what they found; a path that can't be
/// looked at is neither missing nor the wrong kind.
#[test]
fn the_target_checks_name_the_problem() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("f");
    std::fs::write(&file, "a: 1\n").expect("write");
    assert!(check_target(&file).is_ok());
    let missing = check_target(&dir.path().join("none")).expect_err("missing");
    assert!(
        missing
            .to_string()
            .starts_with("configuration file does not yet exist: "),
        "{missing}"
    );
    let directory = check_target(dir.path()).expect_err("a directory");
    assert!(
        directory
            .to_string()
            .starts_with("configuration path is not a regular file: "),
        "{directory}"
    );
    // Under a regular file: not a directory, not "does not yet exist".
    let under = check_target(&file.join("settings.yml")).expect_err("under a file");
    assert!(
        under.to_string().starts_with("inspect configuration file "),
        "{under}"
    );
}

/// A snapshot reads a regular file up to the cap, and nothing else.
#[test]
fn a_snapshot_reads_regular_files_up_to_the_cap() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("f");
    std::fs::write(&file, b"a: 1\n").expect("write");
    assert_eq!(snapshot(&file).as_deref(), Some("a: 1\n"));
    std::fs::write(&file, vec![b'x'; config::MAX_FILE_BYTES]).expect("write");
    assert_eq!(
        snapshot(&file).map(|b| b.len()),
        Some(config::MAX_FILE_BYTES)
    );
    std::fs::write(&file, vec![b'x'; config::MAX_FILE_BYTES + 1]).expect("write");
    assert_eq!(snapshot(&file), None);
    assert_eq!(snapshot(dir.path()), None);
    assert_eq!(snapshot(&dir.path().join("none")), None);
}
