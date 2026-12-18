use super::*;

/// An invented commit id.
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn a_record_is_written_whole_0644_and_read_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = path(&dir.path().join("var/lib/sb"), Checkout::Sandbox);
    assert_eq!(read(&file), Ok(None));
    write(&file, COMMIT).expect("written");
    assert!(file.ends_with("var/lib/sb/announcements-since-sandbox"));
    assert_eq!(read(&file), Ok(Some(COMMIT.to_owned())));
    let mode = std::fs::metadata(&file)
        .expect("record")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
    let left: Vec<_> = std::fs::read_dir(directory(&file))
        .expect("dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["announcements-since-sandbox"]);
    clear(&file).expect("cleared");
    assert_eq!(read(&file), Ok(None));
    clear(&file).expect("nothing to clear");
}

/// A record removed whose directory's sync then failed is said to be
/// removed, with the failed sync, not "not removed"; one that
/// couldn't be removed ends with what follows.
#[test]
fn a_failed_sync_after_the_removal_is_named_as_one() {
    let file = Path::new("/invented/announcements-since-saltbox");
    let synced = ClearError::Sync(io::Error::other("invented sync failure"));
    assert_eq!(
        not_cleared(Checkout::Saltbox, file, &synced, AGAIN),
        "Saltbox: comparison record /invented/announcements-since-saltbox removed, but its \
         directory's sync failed (invented sync failure)"
    );
    let removal = ClearError::Remove(io::Error::other("invented removal failure"));
    assert_eq!(
        not_cleared(Checkout::Saltbox, file, &removal, AGAIN),
        "Saltbox: comparison record /invented/announcements-since-saltbox not removed \
         (invented removal failure); the next update compares since it again"
    );
}

/// A directory where the record goes can't be removed, read or
/// written: the warning says so, not that the next update compares
/// since it.
#[test]
fn a_directory_at_the_record_is_named_as_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = path(dir.path(), Checkout::Saltbox);
    std::fs::create_dir(&file).expect("a directory in its place");
    let warning = removed(Checkout::Saltbox, &file).expect("not removed");
    let start = format!(
        "Saltbox: comparison record {} not removed (",
        file.display()
    );
    assert!(warning.starts_with(&start), "{warning}");
    assert!(
        warning.ends_with("); it is a directory, which no update can read or write: remove it"),
        "{warning}"
    );
    assert!(file.is_dir());
}

#[test]
fn a_record_that_isnt_a_commit_id_is_unreadable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = path(dir.path(), Checkout::Saltbox);
    for text in [
        "",
        "main\n",
        &COMMIT[..39],
        &COMMIT.to_uppercase(),
        &format!("{COMMIT}\n{COMMIT}\n"),
    ] {
        std::fs::write(&file, text).expect("record");
        assert_eq!(read(&file), Err("not a commit id".to_owned()), "{text:?}");
    }
    std::fs::write(&file, "a".repeat(64)).expect("record");
    assert_eq!(read(&file), Ok(Some("a".repeat(64))));
}
