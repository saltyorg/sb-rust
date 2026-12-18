use super::*;

fn discards(commits: usize, detached: usize, tracked: usize, untracked: usize) -> Discards {
    let names = |n: usize| (0..n).map(|i| format!("f{i}")).collect();
    Discards {
        branch: "master".to_owned(),
        commits,
        detached,
        changes: Changes {
            tracked: names(tracked),
            untracked: names(untracked),
        },
    }
}

#[test]
fn the_summary_names_each_count_in_words() {
    assert_eq!(discards(0, 0, 0, 0).summary(), "");
    assert!(discards(0, 0, 0, 0).is_empty());
    assert_eq!(discards(0, 0, 0, 1).summary(), "1 untracked file");
    assert_eq!(
        discards(0, 0, 2, 1).summary(),
        "2 tracked changes and 1 untracked file"
    );
    assert_eq!(
        discards(2, 1, 1, 3).summary(),
        "2 local commits on 'master', 1 commit only on the detached HEAD, \
         1 tracked change and 3 untracked files"
    );
    assert_eq!(
        discards(1, 2, 0, 0).summary(),
        "1 local commit on 'master' and 2 commits only on the detached HEAD"
    );
    for (one, empty) in [
        (discards(1, 0, 0, 0), false),
        (discards(0, 1, 0, 0), false),
        (discards(0, 0, 1, 0), false),
    ] {
        assert_eq!(one.is_empty(), empty, "{one:?}");
    }
    assert_eq!(discards(0, 0, 2, 3).changes.count(), 5);
}
