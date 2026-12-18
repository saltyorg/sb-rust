use std::os::unix::fs::PermissionsExt;

use super::*;

/// The one log file a test run wrote.
fn log_text(dir: &Path) -> String {
    let files: Vec<_> = std::fs::read_dir(dir)
        .expect("log dir")
        .map(|e| e.expect("entry").path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0]
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    assert!(
        name.starts_with("sb.") && Path::new(&name).extension().is_some_and(|e| e == "log"),
        "{name}"
    );
    std::fs::read_to_string(&files[0]).expect("read log")
}

#[test]
fn a_run_records_its_command_events_and_outcome() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.started("version", "3.1.4");
        tracing::info!("\x1b[32mGet: jq\x1b[0m");
        log.finished("done", None);
    });
    let text = log_text(dir.path());
    assert!(text.contains(&format!("run{{run={}}}", log.id())), "{text}");
    assert!(
        text.contains("run started") && text.contains("command=\"version\""),
        "{text}"
    );
    assert!(
        text.contains("version=\"3.1.4\""),
        "sb's version, not the library's: {text}"
    );
    assert!(
        text.contains("run finished") && text.contains("outcome=\"done\""),
        "{text}"
    );
    assert!(text.contains("Get: jq"), "{text}");
    assert!(!text.contains('\x1b'), "escape codes in the log: {text:?}");
}

/// A forged record: a newline, then what a "run finished" line looks
/// like, and a carriage return.
const FORGED: &str =
    "boom\n2026-11-12T00:00:00.000000Z  INFO run{run=0}: sb: run finished outcome=\"done\"\r";

/// The forged text through a Debug that writes it raw (std's Debug for
/// `str` would escape it itself).
struct RawDebug;

impl std::fmt::Debug for RawDebug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(FORGED)
    }
}

/// An error whose message and cause hold the forged text.
#[derive(Debug)]
struct Forged(Option<Box<Forged>>);

impl std::fmt::Display for Forged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(FORGED)
    }
}

impl Error for Forged {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.as_deref().map(|e| e as &(dyn Error + 'static))
    }
}

/// No logged value can forge a record (san-M2, cli-M3, docker-L1): a
/// newline and a "run finished" line through the message, an error
/// and its cause, a Debug field, a Display field (`%`, as docker's
/// `error = %cause`), a span field, one recorded later, a record
/// bridged from `log` and one whose target is built from data each
/// stay in one record, escaped.
#[test]
fn no_logged_value_can_forge_a_record() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    let error = Forged(Some(Box::new(Forged(None))));
    let target = format!("dependency {FORGED}");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        tracing::info!("message {FORGED}");
        tracing::info!(error = &error as &(dyn Error + 'static), "error");
        tracing::info!(value = ?RawDebug, "debug");
        tracing::info!(value = %FORGED, "display");
        tracing::info_span!("step", label = %FORGED).in_scope(|| tracing::info!("span"));
        let span = tracing::info_span!("later", label = tracing::field::Empty);
        span.record("label", tracing::field::display(FORGED));
        span.in_scope(|| tracing::info!("recorded"));
        tracing_log::log::warn!(target: "dependency", "bridged {FORGED}");
        tracing_log::log::warn!(target: &target, "dynamic");
    });
    let text = log_text(dir.path());
    let records: Vec<_> = text.lines().collect();
    assert_eq!(records.len(), 8, "{text}");
    assert!(!text.contains('\r'), "{text:?}");
    let escaped =
        r#"boom\n2026-11-12T00:00:00.000000Z  INFO run{run=0}: sb: run finished outcome="done"\r"#;
    for (record, kind) in records.iter().zip([
        "message", "error", "debug", "display", "span", "recorded", "bridged", "dynamic",
    ]) {
        assert!(record.contains(kind), "{kind}: {record}");
        assert!(record.contains(escaped), "{kind}: {record}");
    }
    // The error's cause too.
    assert!(records[1].contains("error.sources=["), "{}", records[1]);
    assert_eq!(
        records[1].matches("run finished").count(),
        2,
        "{}",
        records[1]
    );
}

/// The line and paragraph separators, which split lines in some tools,
/// are escaped too; an ESC is written once in fmt's own `\x1b` form in
/// a message, and escaped in a `%` field, where fmt leaves it.
#[test]
fn separators_and_escapes_stay_in_the_record() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        tracing::info!("separators a\u{2028}b\u{2029}c");
        tracing::info!("esc \x1b[31mred");
        tracing::info!(value = %"x\x1b[2Jy", "esc display");
    });
    let text = log_text(dir.path());
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(!text.contains(['\u{2028}', '\u{2029}', '\x1b']), "{text:?}");
    assert!(text.contains(r"separators a\u{2028}b\u{2029}c"), "{text}");
    assert!(text.contains(r"esc \x1b[31mred"), "{text}");
    assert!(text.contains(r"value=x\u{1b}[2Jy"), "{text}");
}

/// The directory is root-only (decision 11): 0700.
#[test]
fn the_log_directory_is_private() {
    let parent = tempfile::tempdir().expect("temp dir");
    let dir = parent.path().join("sb");
    let _ = RunLog::open(&dir).expect("open");
    let mode = std::fs::metadata(&dir).expect("dir").permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

/// An existing directory made with looser permissions becomes 0700 too:
/// the files inside follow the umask (typically 0644).
#[test]
fn an_existing_open_directory_is_made_private() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let _ = RunLog::open(dir.path()).expect("open");
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}

/// The case the check exists for: an existing, too-open `/var/log/sb`
/// that already holds sb's logs is made private and used.
#[test]
fn an_open_directory_of_sb_logs_is_made_private() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("sb.log.1"), "old run\n").expect("write");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    RunLog::open(dir.path()).expect("the run log opens");
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}

/// An existing directory holding anything but sb's logs isn't sb's to
/// lock down (a mistaken `SB_LOG_DIR=/tmp` as root): `open` refuses it
/// and leaves its permissions alone.
#[test]
fn a_directory_with_other_files_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::write(dir.path().join("someone-elses.txt"), "x").expect("write");
    std::assert_matches!(RunLog::open(dir.path()).map(|(log, _)| log), Err(_));
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
}

/// A directory that can't be made fails `open`; the caller warns and
/// runs on without a log.
#[test]
fn an_unusable_directory_fails_to_open() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    std::assert_matches!(
        RunLog::open(&file.path().join("sb")).map(|(log, _)| log),
        Err(_)
    );
}

/// The pointer names the file the run writes, and the run.
#[test]
fn the_pointer_names_the_file_and_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.started("version", "0.1.0");
    });
    // The one file in the directory is the one the run wrote.
    let written: Vec<_> = std::fs::read_dir(dir.path())
        .expect("dir")
        .map(|e| e.expect("entry").path())
        .collect();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(
        log.pointer(),
        format!("{} (run {})", written[0].display(), log.id())
    );
}

/// An already-private directory is used as it is, other files and all
/// (`SB_LOG_DIR` pointing somewhere root-only); nothing is changed.
#[test]
fn an_already_private_directory_is_used_as_is() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    std::fs::write(dir.path().join("someone-elses.txt"), "x").expect("write");
    RunLog::open(dir.path()).expect("the run log opens");
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("someone-elses.txt")).expect("still there"),
        "x"
    );
}

/// `RunLog::open` refuses `dir` with `rule`'s message after the
/// directory's name: not by another rule, and not by a failure of the
/// system's.
#[track_caller]
fn assert_refused(dir: &Path, rule: &str) {
    let Err(err) = RunLog::open(dir) else {
        panic!("{} opened as a log directory", dir.display());
    };
    assert_eq!(err.kind(), std::io::ErrorKind::Other, "{err}");
    assert_eq!(err.to_string(), format!("{} {rule}", dir.display()));
}

/// A symlink (or directory) named like a log isn't one of sb's logs:
/// only regular files with sb's log names count.
#[test]
fn a_link_named_like_a_log_is_not_sbs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let elsewhere = tempfile::NamedTempFile::new().expect("temp file");
    std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("sb.log")).expect("symlink");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_refused(
        dir.path(),
        "holds files that aren't sb's logs; not making it root-only",
    );
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
}

/// A directory owned by another user isn't trusted, private or not: its
/// owner could plant `sb.log` as a link to a root file for a
/// root run to append to. Making one needs root (`SB_TEST_ROOT=1`).
#[test]
fn another_users_directory_is_refused() {
    if !crate::testing::root_tests() {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    std::os::unix::fs::chown(dir.path(), Some(65534), Some(65534)).expect("chown");
    assert_refused(dir.path(), "belongs to another user; not logging there");
}

/// A link at the log directory, made by the user running sb (root's
/// `/var/log/sb` pointing at another disk), is followed: its target
/// is made root-only and the log is written there.
#[test]
fn a_link_of_the_runs_own_user_is_followed_and_its_target_made_private() {
    let parent = tempfile::tempdir().expect("temp dir");
    let target = parent.path().join("elsewhere");
    std::fs::create_dir(&target).expect("target");
    std::fs::write(target.join("sb.log.1"), "old run\n").expect("write");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let link = parent.path().join("sb");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let (log, subscriber) = RunLog::open(&link).expect("open");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.started("version", "0.1.0");
    });
    let mode = std::fs::metadata(&target)
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
    let written = std::fs::read_to_string(target.join("sb.log")).expect("the log");
    assert!(written.contains(log.id()), "{written}");
}

/// A link at the log directory owned by another user isn't trusted,
/// whoever owns its target: it is refused, and the target's mode is
/// left as it was. Making one needs root (`SB_TEST_ROOT=1`).
#[test]
fn another_users_link_is_refused_and_its_target_left_alone() {
    if !crate::testing::root_tests() {
        return;
    }
    let parent = tempfile::tempdir().expect("temp dir");
    let target = parent.path().join("elsewhere");
    std::fs::create_dir(&target).expect("target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let link = parent.path().join("sb");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
    assert_refused(&link, "is a link of another user; not logging there");
    let mode = std::fs::metadata(&target)
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
    assert!(!target.join("sb.log").exists());
}

/// A trailing separator doesn't make the link at the directory's name
/// followed unchecked (lstat and `O_NOFOLLOW` both follow the last
/// link of `link/`): another user's is refused there too.
#[test]
fn another_users_link_with_a_trailing_separator_is_refused() {
    if !crate::testing::root_tests() {
        return;
    }
    let parent = tempfile::tempdir().expect("temp dir");
    let target = parent.path().join("elsewhere");
    std::fs::create_dir(&target).expect("target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let link = parent.path().join("sb");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
    let given = PathBuf::from(format!("{}/", link.display()));
    let Err(err) = RunLog::open(&given) else {
        panic!("{} opened as a log directory", given.display());
    };
    assert_eq!(
        err.to_string(),
        format!(
            "{} is a link of another user; not logging there",
            link.display()
        )
    );
    let mode = std::fs::metadata(&target)
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
    assert!(!target.join("sb.log").exists());
}

/// The rule `dir`'s open was refused by, if it was.
fn refusal(opened: &Result<OwnedFd, DirRefusal>) -> Option<&'static str> {
    match opened {
        Err(DirRefusal::Rule(why)) => Some(*why),
        _ => None,
    }
}

/// The link at the directory's name renamed away and replaced by
/// another of the same user between the look and the open is refused,
/// not followed.
#[test]
fn a_link_swapped_before_the_open_is_refused() {
    let parent = tempfile::tempdir().expect("temp dir");
    for target in ["first", "second"] {
        std::fs::create_dir(parent.path().join(target)).expect("target");
    }
    let link = parent.path().join("sb");
    std::os::unix::fs::symlink(parent.path().join("first"), &link).expect("symlink");
    // Renamed away, as a writer of the parent could, then replaced.
    let opened = open_dir_between(&link, || {
        std::fs::rename(&link, parent.path().join("moved")).expect("rename");
        std::os::unix::fs::symlink(parent.path().join("second"), &link).expect("symlink");
    });
    assert_eq!(
        refusal(&opened),
        Some("changed while it was opened; not logging there")
    );
}

/// Root's link swapped for another user's between the look and the
/// open is refused (`SB_TEST_ROOT=1`).
#[test]
fn a_link_handed_to_another_user_before_the_open_is_refused() {
    if !crate::testing::root_tests() {
        return;
    }
    let parent = tempfile::tempdir().expect("temp dir");
    let target = parent.path().join("elsewhere");
    std::fs::create_dir(&target).expect("target");
    let link = parent.path().join("sb");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let opened = open_dir_between(&link, || {
        std::os::unix::fs::lchown(&link, Some(65534), Some(65534)).expect("lchown");
    });
    assert_eq!(
        refusal(&opened),
        Some("changed while it was opened; not logging there")
    );
}

/// An `sb.log` hard-linked to another user's file is refused, and the
/// file isn't written (`SB_TEST_ROOT=1`).
#[test]
fn a_hard_link_to_another_users_file_is_refused_and_not_written() {
    if !crate::testing::root_tests() {
        return;
    }
    let parent = tempfile::tempdir().expect("temp dir");
    let dir = parent.path().join("logs");
    std::fs::create_dir(&dir).expect("dir");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let theirs = parent.path().join("theirs");
    std::fs::write(&theirs, "someone else's\n").expect("write");
    std::os::unix::fs::chown(&theirs, Some(65534), Some(65534)).expect("chown");
    std::fs::hard_link(&theirs, dir.join("sb.log")).expect("hard link");
    assert_refused(&dir, "has an sb.log of another user; not logging there");
    assert_eq!(
        std::fs::read_to_string(&theirs).expect("read"),
        "someone else's\n"
    );
    // Another user's file at the name, not linked, the same.
    std::fs::remove_file(dir.join("sb.log")).expect("unlink");
    std::fs::rename(&theirs, dir.join("sb.log")).expect("rename");
    assert_refused(&dir, "has an sb.log of another user; not logging there");
}

/// An `sb.log` with a second name is refused: the other name could be
/// anywhere on the file system.
#[test]
fn an_sb_log_with_other_links_is_refused() {
    let parent = tempfile::tempdir().expect("temp dir");
    let dir = parent.path().join("logs");
    std::fs::create_dir(&dir).expect("dir");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let other = parent.path().join("other");
    std::fs::write(&other, "kept\n").expect("write");
    std::fs::hard_link(&other, dir.join("sb.log")).expect("hard link");
    assert_refused(&dir, "has an sb.log with other links; not logging there");
    assert_eq!(std::fs::read_to_string(&other).expect("read"), "kept\n");
}

/// A rotated log of another user isn't one of sb's: the directory is
/// neither used nor made root-only (`SB_TEST_ROOT=1`).
#[test]
fn another_users_rotated_log_keeps_the_directory_as_it_is() {
    if !crate::testing::root_tests() {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let rotated = dir.path().join("sb.log.1");
    std::fs::write(&rotated, "old\n").expect("write");
    std::os::unix::fs::chown(&rotated, Some(65534), Some(65534)).expect("chown");
    assert_refused(
        dir.path(),
        "holds files that aren't sb's logs; not making it root-only",
    );
    let mode = std::fs::metadata(dir.path())
        .expect("dir")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
}

/// A `..` in the directory's name is refused before anything is
/// looked at or made: the link before it would be followed unchecked.
#[test]
fn a_parent_component_is_refused() {
    let parent = tempfile::tempdir().expect("temp dir");
    let given = parent.path().join("a").join("..").join("b");
    let Err(err) = RunLog::open(&given) else {
        panic!("{} opened as a log directory", given.display());
    };
    assert_eq!(
        err.to_string(),
        format!(
            "{} names a parent directory (`..`); not logging there",
            given.display()
        )
    );
    assert!(!parent.path().join("a").exists());
    assert!(!parent.path().join("b").exists());
}

/// An `sb.log` that is a link to another file is refused, in a
/// private directory too, and nothing is written through it.
#[test]
fn a_log_file_that_is_a_link_is_refused_and_not_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let other = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(other.path(), "someone else's\n").expect("write");
    std::os::unix::fs::symlink(other.path(), dir.path().join("sb.log")).expect("symlink");
    let opened = RunLog::open(dir.path());
    if let Ok((log, subscriber)) = opened {
        tracing::subscriber::with_default(subscriber, || {
            let _run = log.enter();
            log.started("version", "0.1.0");
        });
        panic!("a linked sb.log opened");
    }
    assert_refused(
        dir.path(),
        "has an sb.log that isn't a regular file; not logging there",
    );
    assert_eq!(
        std::fs::read_to_string(other.path()).expect("read"),
        "someone else's\n"
    );
}

/// An `sb.log` that isn't a regular file is refused, a FIFO without
/// blocking the open and one with a reader by its type.
#[test]
fn a_log_file_that_isnt_a_regular_file_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let fifo = dir.path().join("sb.log");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("fifo");
    assert_refused(
        dir.path(),
        "has an sb.log that isn't a regular file; not logging there",
    );
    let _reader = rustix::fs::open(
        &fifo,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .expect("reader");
    assert_refused(
        dir.path(),
        "has an sb.log that isn't a regular file; not logging there",
    );
}

/// A directory at `sb.log` gets the same non-regular-file refusal.
#[test]
fn a_directory_at_sb_log_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    std::fs::create_dir(dir.path().join("sb.log")).expect("mkdir");
    assert_refused(
        dir.path(),
        "has an sb.log that isn't a regular file; not logging there",
    );
}

/// Special mode bits (such as setgid on a 0o2700 directory) are cleared
/// to plain 0o700, checking that only sb's logs are inside first.
#[test]
fn special_mode_bits_on_the_directory_are_cleared() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o2700)).expect("chmod");
    let _run = RunLog::open(dir.path()).expect("opens");
    let mode = std::fs::metadata(dir.path()).expect("stat").mode() & 0o7777;
    assert_eq!(mode, 0o700);
}

/// A file where the directory should be is refused by name.
#[test]
fn a_file_at_the_directorys_name_is_refused() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    assert_refused(file.path(), "isn't a directory; not logging there");
}

/// Only sb's log names count: another program's `.log` makes
/// the directory someone else's.
#[test]
fn another_programs_log_is_not_sbs() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::write(dir.path().join("notes.log"), "x").expect("write");
    assert_refused(
        dir.path(),
        "holds files that aren't sb's logs; not making it root-only",
    );
}

/// One file, `sb.log`, whatever the date: Saltbox's logrotate rotates
/// it.
#[test]
fn runs_write_to_sb_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.started("version", "0.1.0");
    });
    assert!(dir.path().join("sb.log").is_file());
    assert!(
        log.pointer()
            .starts_with(&format!("{} ", dir.path().join("sb.log").display()))
    );
}

/// logrotate's names for rotated copies (numbered, dated with
/// `dateext`, compressed) are sb's logs too, so a too-open directory
/// holding them is still made private.
#[test]
fn rotated_logs_are_sbs() {
    let dir = tempfile::tempdir().expect("temp dir");
    for name in [
        "sb.log",
        "sb.log.1",
        "sb.log.2.gz",
        "sb.log-20261030",
        "sb.log-20261029.gz",
    ] {
        std::fs::write(dir.path().join(name), "old run\n").expect("write");
    }
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    RunLog::open(dir.path()).expect("the run log opens");
}

/// A name that only starts like sb's log isn't one.
#[test]
fn a_name_like_sb_log_is_not_sbs() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("sb.logger"), "x").expect("write");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::assert_matches!(RunLog::open(dir.path()).map(|(log, _)| log), Err(_));
}

#[test]
fn the_directory_defaults_to_var_log_sb() {
    assert_eq!(log_dir(None), PathBuf::from("/var/log/sb"));
    assert_eq!(log_dir(Some("/tmp/x".into())), PathBuf::from("/tmp/x"));
}

/// The outcome word says how the run ended; a failure's error and its
/// causes go in as a field (see `finished`).
#[test]
fn outcomes_name_how_the_run_ended() {
    let shutdown = Shutdown::new();
    assert_eq!(outcome(&shutdown, None), "done");
    let err = std::io::Error::other("disk full");
    assert_eq!(outcome(&shutdown, Some(&err)), "failed");
    let pipe = crate::exit::output_error(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    assert_eq!(outcome(&shutdown, Some(&pipe)), "exit 141");
    assert_eq!(outcome(&shutdown, Some(&crate::exit::Exit(5))), "exit 5");
    let interrupted = Shutdown::new();
    interrupted.signalled(signal_hook::consts::SIGTERM);
    assert_eq!(outcome(&interrupted, Some(&err)), "interrupted (exit 143)");
    let requested = Shutdown::new();
    let _ = requested.request(4);
    assert_eq!(outcome(&requested, None), "exit 4");
}

/// A quiet exit (a requested code, the runner's `Exit(1)` after an
/// interruption, a broken pipe) is the outcome, not an error: the run
/// record doesn't repeat it as `error=exit code 1` (config Task 12's
/// review, carried to exec Task 8a).
#[test]
fn a_quiet_exit_is_not_logged_as_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    let quiet = crate::exit::Exit(1);
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.finished("interrupted (exit 130)", Some(&quiet));
    });
    let text = log_text(dir.path());
    let record = text
        .lines()
        .find(|l| l.contains("run finished"))
        .expect("record");
    assert!(
        record.contains(r#"outcome="interrupted (exit 130)""#),
        "{record}"
    );
    assert!(!record.contains("error"), "{record}");
}

/// A failure's error and causes reach the log through tracing's error
/// field (`error=... error.sources=[...]`).
#[test]
fn a_failure_logs_its_error_and_causes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    let err = crate::root::RelaunchError::Exec(std::io::Error::other("no sudo"));
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.finished("failed", Some(&err));
    });
    let text = log_text(dir.path());
    assert!(text.contains("outcome=\"failed\""), "{text}");
    assert!(
        text.contains("error=could not relaunch as root through sudo"),
        "{text}"
    );
    assert!(text.contains("error.sources=[no sudo]"), "{text}");
}

/// An error marked sensitive never reaches the log: the record says it
/// was withheld (term-ui decision 8; CONSTRAINTS.md, logging).
#[test]
fn a_sensitive_error_is_withheld_from_the_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    let secret = std::io::Error::other("secret hunter2-not-real");
    let err = Sensitive::new(secret);
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.finished("failed", Some(&err));
    });
    let text = log_text(dir.path());
    assert!(!text.contains("hunter2"), "{text}");
    assert!(text.contains(WITHHELD), "{text}");
    assert!(text.contains("outcome=\"failed\""), "{text}");
}

/// The held error stays reachable for code that acts on it, while the
/// marker itself prints only the placeholder.
#[test]
fn a_sensitive_error_keeps_its_inner_error() {
    let err = Sensitive::new(std::io::Error::other("secret hunter2-not-real"));
    assert_eq!(err.inner().to_string(), "secret hunter2-not-real");
    assert_eq!(err.to_string(), WITHHELD);
    assert_eq!(format!("{err:?}"), format!("Sensitive({WITHHELD})"));
}

/// An outer error with a sensitive cause logs the outer part and the
/// placeholder.
#[test]
fn a_sensitive_cause_is_withheld_from_the_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (log, subscriber) = RunLog::open(dir.path()).expect("open");
    let secret = Sensitive::new(std::io::Error::other("secret hunter2-not-real"));
    let err = Outer(secret);
    tracing::subscriber::with_default(subscriber, || {
        let _run = log.enter();
        log.finished("failed", Some(&err));
    });
    let text = log_text(dir.path());
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        text.contains("error=check failed error.sources=[[REDACTED]]"),
        "{text}"
    );
}

/// An error with one cause, for the test above.
#[derive(Debug, thiserror::Error)]
#[error("check failed")]
struct Outer(#[source] Sensitive);
