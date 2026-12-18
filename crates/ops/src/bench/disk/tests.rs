use std::cell::Cell as Counter;
use std::os::unix::fs::PermissionsExt as _;

use sb_cli_core::theme::Theme;

use super::*;

const SMALL: Size = Size {
    blocks: 4,
    block: 4096,
};

fn entries(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| entry.expect("entry").path())
        .collect()
}

#[test]
fn the_default_run_is_one_gib_in_512_kib_blocks() {
    assert_eq!(
        Size::default(),
        Size {
            blocks: 2048,
            block: 524_288,
        }
    );
    assert_eq!(Size::default().bytes(), 1 << 30);
    assert_eq!(MIN_FREE, 2 << 30);
    assert_eq!(RUNS, 3);
}

#[test]
fn a_run_writes_every_block_into_a_private_file_and_removes_it() {
    let dir = tempfile::tempdir().expect("dir");
    let asked = Counter::new(0);
    let elapsed = run(dir.path(), SMALL, &Shutdown::new(), || {
        // During the run: one file, 0600, holding the blocks so far.
        let files = entries(dir.path());
        assert_eq!(files.len(), 1, "{files:?}");
        let meta = std::fs::metadata(&files[0]).expect("meta");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.len(), asked.get() * 4096);
        assert!(
            files[0]
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".sb-bench-"))
        );
        asked.set(asked.get() + 1);
        true
    })
    .expect("run");
    assert_eq!(asked.get(), 4);
    assert!(elapsed > Duration::ZERO);
    assert_eq!(entries(dir.path()), Vec::<std::path::PathBuf>::new());
}

#[test]
fn stopping_between_blocks_removes_the_file() {
    let dir = tempfile::tempdir().expect("dir");
    let asked = Counter::new(0);
    let err = run(dir.path(), SMALL, &Shutdown::new(), || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    })
    .expect_err("stopped");
    assert!(matches!(err, RunError::Interrupted), "{err}");
    assert_eq!(asked.get(), 3);
    assert_eq!(entries(dir.path()), Vec::<std::path::PathBuf>::new());
}

#[test]
fn a_directory_it_cannot_create_in_is_a_create_error() {
    let dir = tempfile::tempdir().expect("dir");
    // A regular file, not a directory: creation fails even for root.
    let file = dir.path().join("file");
    std::fs::write(&file, "").expect("file");
    let err = run(&file, SMALL, &Shutdown::new(), || true).expect_err("refused");
    assert!(matches!(err, RunError::Create(_)), "{err}");
    assert!(err.to_string().starts_with("creating the test file: "));
}

#[test]
fn the_rate_is_in_megabytes_per_second() {
    assert!((rate(1 << 30, Duration::from_secs(2)) - 536.870_912).abs() < 1e-6);
    assert!((rate(500_000, Duration::from_millis(500)) - 1.0).abs() < 1e-9);
    // No division by zero.
    assert!(rate(1, Duration::ZERO).is_finite());
}

fn rendered(outcome: &Outcome) -> String {
    table(outcome).render(&Theme::plain(), false, None)
}

#[test]
fn the_table_shows_each_run_and_their_average() {
    let text = rendered(&Outcome::Runs(vec![Some(100.0), Some(200.04), Some(300.0)]));
    // The rates right-aligned in a 14-wide column after the 21-wide
    // label column.
    assert_eq!(
        text,
        "\
1st run                  100.0 MB/s
2nd run                  200.0 MB/s
3rd run                  300.0 MB/s
Average                  200.0 MB/s"
    );
}

#[test]
fn a_failed_run_is_left_out_of_the_average() {
    let text = rendered(&Outcome::Runs(vec![Some(100.0), None, Some(301.0)]));
    assert!(
        text.contains("\n2nd run                 Test failed\n"),
        "{text}"
    );
    assert!(
        text.ends_with("\nAverage                  200.5 MB/s"),
        "{text}"
    );
    let text = rendered(&Outcome::Runs(vec![None, None, None]));
    assert!(
        text.ends_with("\nAverage                 Test failed"),
        "{text}"
    );
}

#[test]
fn a_skipped_test_has_one_row() {
    let text = rendered(&Outcome::Skipped(NO_SPACE));
    assert_eq!(text, format!("Skipped              {NO_SPACE}"));
    assert!(!text.contains("run"), "{text}");
}
