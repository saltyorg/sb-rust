use super::*;

#[test]
fn sb_journal_dir_replaces_the_local_journal() {
    assert_eq!(journal_source(None), Source::Local);
    assert_eq!(
        journal_source(Some("/x/journal".into())),
        Source::Directory("/x/journal".into())
    );
}
