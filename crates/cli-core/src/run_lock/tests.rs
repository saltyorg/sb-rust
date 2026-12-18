use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn token() -> CancellationToken {
    CancellationToken::new()
}

/// Another open of the file, holding the lock (`flock` is per open
/// file, so this process's own second open conflicts), with `record`.
fn hold(dir: &Path, record: &str) -> File {
    let file = open(dir).expect("open");
    file.try_lock().expect("lock");
    file.set_len(0).expect("truncate");
    file.write_all_at(record.as_bytes(), 0).expect("record");
    file
}

/// Under the fork lock's exclusive side, from the first open to the
/// second take: a child another test forked meanwhile would share the
/// lock's open file until its exec ([`open`]), and still hold the lock
/// when it is taken again. Every child this crate's unit tests start
/// takes the shared side, as sb-exec's children do; the fork lock's own
/// tests wait their turn (`one_at_a_time`).
#[test]
fn a_free_lock_is_taken_at_once_and_records_its_holder() {
    let dir = tempfile::tempdir().expect("dir");
    let lock = dir.path().join("sb");
    let mut told = 0;
    let _one = crate::fork_lock::one_at_a_time();
    crate::fork_lock::writing(|| {
        let taken = take(&lock, "sb install", &token(), |_| told += 1).expect("taken");
        assert!(matches!(
            taken,
            Taken::Held {
                waited_for: None,
                ..
            }
        ));
        assert_eq!(told, 0);
        let record = std::fs::read_to_string(lock.join(FILE)).expect("record");
        assert_eq!(record, format!("{}\nsb install\n", std::process::id()));
        let mode =
            |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&lock), 0o700);
        assert_eq!(mode(&lock.join(FILE)), 0o600);
        // Dropped, it is free again.
        drop(taken);
        let again = take(&lock, "sb update", &token(), |_| told += 1).expect("again");
        assert!(matches!(again, Taken::Held { .. }));
        assert_eq!(told, 0);
    });
}

/// std opens the lock close-on-exec: no program sb starts keeps it.
#[test]
fn the_lock_file_is_closed_on_exec() {
    let dir = tempfile::tempdir().expect("dir");
    let file = open(dir.path()).expect("open");
    let flags = rustix::io::fcntl_getfd(&file).expect("flags");
    assert!(flags.contains(rustix::io::FdFlags::CLOEXEC), "{flags:?}");
}

#[test]
fn a_held_lock_is_waited_for_and_named_once() {
    let dir = tempfile::tempdir().expect("dir");
    // Pid 1 is init: never this test's ancestor list (which stops
    // before it).
    let holder = hold(dir.path(), "1\nsb update\n");
    let cancel = token();
    let (told, waiting) = std::sync::mpsc::channel();
    let (result, held_for) = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            take(dir.path(), "sb install", &cancel, |holder| {
                let _ = told.send(holder.cloned());
            })
        });
        // Released only once the waiter has said it waits, and two
        // polls later.
        let seen = waiting.recv().expect("told");
        let since = Instant::now();
        std::thread::sleep(POLL * 2);
        // Read before the release: once it's released the waiter can
        // take the lock and stop its clock before this thread reads.
        let held_for = since.elapsed();
        drop(holder);
        assert_eq!(waiting.try_recv().ok(), None, "told twice");
        (
            waiter.join().expect("waiter").map(|taken| (taken, seen)),
            held_for,
        )
    });
    let (taken, seen) = result.expect("taken");
    let expected = Holder {
        pid: 1,
        command: "sb update".to_owned(),
    };
    assert_eq!(seen, Some(expected.clone()));
    match taken {
        Taken::Held {
            waited, waited_for, ..
        } => {
            assert!(waited >= held_for, "{waited:?} {held_for:?}");
            assert_eq!(waited_for, Some(expected));
        }
        Taken::Nested(_) => panic!("nested"),
    }
}

#[test]
fn a_cancelled_wait_is_interrupted() {
    let dir = tempfile::tempdir().expect("dir");
    let _holder = hold(dir.path(), "garbage");
    let token = token();
    let (told, waiting) = std::sync::mpsc::channel();
    let (result, seen) = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            take(dir.path(), "sb install", &token, |holder| {
                let _ = told.send(holder.cloned());
            })
        });
        let seen = waiting.recv().expect("told");
        token.cancel();
        (waiter.join().expect("waiter"), seen)
    });
    assert!(matches!(result, Err(LockError::Interrupted)), "{result:?}");
    // An unreadable record: no holder named.
    assert_eq!(seen, None);
}

#[test]
fn an_ancestors_lock_is_this_runs() {
    let dir = tempfile::tempdir().expect("dir");
    let parent = std::os::unix::process::parent_id();
    let _holder = hold(dir.path(), &format!("{parent}\nsb install\n"));
    let taken = take(dir.path(), "sb install", &token(), |_| panic!("waited")).expect("taken");
    assert!(
        matches!(&taken, Taken::Nested(holder) if holder.pid == parent),
        "{taken:?}"
    );
    // The holder's record is left as it was.
    let record = std::fs::read_to_string(dir.path().join(FILE)).expect("record");
    assert_eq!(record, format!("{parent}\nsb install\n"));
}

#[test]
fn an_unsafe_directory_or_file_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let open_dir = dir.path().join("open");
    std::fs::create_dir(&open_dir).expect("dir");
    std::fs::set_permissions(&open_dir, std::fs::Permissions::from_mode(0o777)).expect("chmod");
    assert!(matches!(
        take(&open_dir, "sb install", &token(), |_| {}),
        Err(LockError::UnsafeDir { .. })
    ));
    let linked = dir.path().join("linked");
    std::os::unix::fs::symlink(dir.path(), &linked).expect("link");
    assert!(matches!(
        take(&linked, "sb install", &token(), |_| {}),
        Err(LockError::UnsafeDir { .. })
    ));
    // A link where the file goes isn't followed.
    let with_link = dir.path().join("with-link");
    DirBuilder::new()
        .mode(0o700)
        .create(&with_link)
        .expect("dir");
    std::os::unix::fs::symlink(dir.path().join("elsewhere"), with_link.join(FILE)).expect("link");
    assert!(matches!(
        take(&with_link, "sb install", &token(), |_| {}),
        Err(LockError::File { .. })
    ));
    assert!(!dir.path().join("elsewhere").exists());
    // Nor is a directory there.
    let with_dir = dir.path().join("with-dir");
    DirBuilder::new()
        .mode(0o700)
        .create(&with_dir)
        .expect("dir");
    std::fs::create_dir(with_dir.join(FILE)).expect("dir");
    std::assert_matches!(take(&with_dir, "sb install", &token(), |_| {}), Err(_));
}

/// The directory is made, but not its parent (`/run` isn't sb's to
/// make): a missing parent is the directory's error, naming it, and
/// nothing is created.
#[test]
fn a_missing_parent_is_not_made() {
    let dir = tempfile::tempdir().expect("dir");
    let lock = dir.path().join("run/sb");
    let err = open(&lock).expect_err("refused");
    assert!(
        matches!(&err, LockError::Dir { path, source }
            if *path == lock && source.kind() == io::ErrorKind::NotFound),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .starts_with(&format!("run lock directory {}: ", lock.display())),
        "{err}"
    );
    assert!(!dir.path().join("run").exists());
}

/// Refused as well: a file where the directory goes, and, as root, a
/// directory or file of another user's.
#[test]
fn a_wrong_kind_or_owner_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("file");
    std::fs::write(&file, "").expect("file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    assert!(matches!(
        take(&file, "sb install", &token(), |_| {}),
        Err(LockError::UnsafeDir { .. })
    ));
    if !crate::testing::root_tests() {
        return;
    }
    let nobody = Some(65534);
    let theirs = dir.path().join("theirs");
    DirBuilder::new().mode(0o700).create(&theirs).expect("dir");
    std::os::unix::fs::chown(&theirs, nobody, nobody).expect("chown");
    assert!(matches!(
        take(&theirs, "sb install", &token(), |_| {}),
        Err(LockError::UnsafeDir { .. })
    ));
    let ours = dir.path().join("ours");
    DirBuilder::new().mode(0o700).create(&ours).expect("dir");
    std::fs::write(ours.join(FILE), "").expect("file");
    std::os::unix::fs::chown(ours.join(FILE), nobody, nobody).expect("chown");
    assert!(matches!(
        take(&ours, "sb install", &token(), |_| {}),
        Err(LockError::UnsafeFile { .. })
    ));
}

/// A shorter record over a longer one leaves exactly the new one, and
/// the two lines it starts with parse as the new holder at any point.
#[test]
fn a_record_replaces_a_longer_one() {
    let dir = tempfile::tempdir().expect("dir");
    let file = open(dir.path()).expect("open");
    let long = Holder {
        pid: 4_000_000,
        command: "sb reinstall-python".to_owned(),
    };
    let short = Holder {
        pid: 12,
        command: "sb gha".to_owned(),
    };
    write_record(&file, &long).expect("long");
    // Between the write and the cut, as a waiter could read it.
    let mut between = short.record().into_bytes();
    between.extend_from_slice(&long.record().as_bytes()[between.len()..]);
    assert_eq!(Holder::parse(&between), Some(short.clone()));
    write_record(&file, &short).expect("short");
    let record = std::fs::read_to_string(dir.path().join(FILE)).expect("record");
    assert_eq!(record, short.record());
    assert_eq!(read_record(&file), Some(short));
}

/// A stand-in backup lock in `dir`, its mtime `at`.
fn backup_file(dir: &Path, at: SystemTime) -> PathBuf {
    let path = dir.join(BACKUP_LOCK);
    File::create(&path)
        .expect("file")
        .set_modified(at)
        .expect("mtime");
    path
}

/// The lock and a live backup playbook hold it, however old the lock
/// is; the lock alone, however young, or a playbook alone, hold
/// nothing; a link there is the link's own, not followed.
#[test]
fn a_backup_holds_its_lock_while_its_playbook_runs() {
    let dir = tempfile::tempdir().expect("dir");
    assert_eq!(backup_running(dir.path(), || Some(7)), None);
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    backup_file(dir.path(), old);
    assert_eq!(backup_running(dir.path(), || Some(7)), Some((old, 7)));
    assert_eq!(backup_running(dir.path(), || None), None);
    backup_file(dir.path(), SystemTime::now());
    assert_eq!(backup_running(dir.path(), || None), None);
    let path = dir.path().join(BACKUP_LOCK);
    std::fs::remove_file(&path).expect("rm");
    std::os::unix::fs::symlink("/nonexistent-target", &path).expect("link");
    std::assert_matches!(backup_running(dir.path(), || Some(7)), Some(_));
}

/// Saltbox's cron line, as the venv's Python runs it and as the
/// program itself, and the forms that aren't its backup from this
/// checkout.
#[test]
fn the_backup_playbook_is_known_by_its_arguments() {
    let checkout = Path::new("/srv/git/saltbox");
    let args = |list: &[&str]| list.iter().map(ToString::to_string).collect::<Vec<_>>();
    let no_cwd = || -> Option<PathBuf> { panic!("cwd asked") };
    for line in [
        &[
            "/srv/ansible/venv/bin/python3",
            "/srv/ansible/venv/bin/ansible-playbook",
            "/srv/git/saltbox/backup.yml",
            "--tags",
            "backup2",
        ][..],
        &[
            "python3.12",
            "ansible-playbook",
            "/srv/git/saltbox/backup.yml",
        ],
        &["ansible-playbook", "/srv/git/saltbox/backup.yml"],
        &[
            "/usr/local/bin/ansible-playbook",
            "/srv/git/saltbox/./backup.yml",
        ],
    ] {
        assert!(
            runs_backup_playbook(&args(line), no_cwd, checkout),
            "{line:?}"
        );
    }
    // Relative, run from the checkout: by the working directory.
    for relative in ["backup.yml", "./backup.yml"] {
        let line = args(&["ansible-playbook", relative, "--tags", "backup"]);
        assert!(runs_backup_playbook(
            &line,
            || Some(checkout.to_owned()),
            checkout
        ));
        assert!(!runs_backup_playbook(
            &line,
            || Some(PathBuf::from("/tmp")),
            checkout
        ));
        assert!(!runs_backup_playbook(&line, || None, checkout));
    }
    for line in [
        &[
            "ansible-playbook",
            "/srv/git/saltbox/saltbox.yml",
            "--tags",
            "backup",
        ][..],
        &["ansible-playbook", "/elsewhere/backup.yml"],
        // The program isn't ansible-playbook, whatever its arguments.
        &["grep", "ansible-playbook", "/srv/git/saltbox/backup.yml"],
        &[
            "sudo",
            "/usr/local/bin/ansible-playbook",
            "/srv/git/saltbox/backup.yml",
        ],
        &[
            "less",
            "--x=/a/ansible-playbook",
            "/srv/git/saltbox/backup.yml",
        ],
        &["not-ansible-playbook", "/srv/git/saltbox/backup.yml"],
        &[
            "python3",
            "-c",
            "ansible-playbook",
            "/srv/git/saltbox/backup.yml",
        ],
        &[],
    ] {
        assert!(
            !runs_backup_playbook(&args(line), || None, checkout),
            "{line:?}"
        );
    }
}

/// A root process of this test's own, named and given arguments as the
/// backup's, is found and held until it ends; none is for another
/// checkout. Not root, the test's process isn't one sb would count.
#[test]
fn a_live_backup_playbook_is_found_and_held() {
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().expect("dir");
    let playbook = dir.path().join(BACKUP_PLAYBOOK);
    // Blocked in `read` on a pipe held here: no child of its own.
    // Started under the fork lock, as every child of these tests is.
    let mut child = crate::fork_lock::forking(|| {
        std::process::Command::new("sh")
            .arg0("ansible-playbook")
            .args(["-c", "read -r line", "sh"])
            .arg(&playbook)
            .stdin(std::process::Stdio::piped())
            .spawn()
    })
    .expect("stand-in");
    let pid = i32::try_from(child.id()).expect("pid");
    let root = crate::root::effective_uid() == 0;
    let mut held = BackupPlaybook {
        checkout: dir.path(),
        held: None,
    };
    let found = (0..50).find_map(|_| {
        let seen = held.alive();
        if seen.is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        seen
    });
    let elsewhere = tempfile::tempdir().expect("dir");
    let other = find_backup_playbook(elsewhere.path()).map(|process| process.pid());
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(other, None);
    // Only a root process is looked for: a run that isn't root checks
    // that it finds none, and ends there; it skips nothing, so it
    // isn't listed. The euid, not root_tests(): the stand-in is found
    // whenever this process is root, asked for or not.
    if !root {
        assert_eq!(found, None);
        return;
    }
    assert_eq!(found, Some(pid));
    std::assert_matches!(held.held, Some(_));
    // Ended: the held process says so, and no other is found.
    assert_eq!(held.alive(), None);
}

#[test]
fn a_running_backup_is_waited_for_once_and_named() {
    let dir = tempfile::tempdir().expect("dir");
    let since = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let path = backup_file(dir.path(), since);
    let cancel = token();
    let (told, waiting) = std::sync::mpsc::channel();
    let (result, seen, held_for) = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            wait_for_backup_with(
                dir.path(),
                &cancel,
                |at| {
                    let _ = told.send(at);
                },
                || Some(7),
            )
        });
        let seen = waiting.recv().expect("told");
        let from = Instant::now();
        std::thread::sleep(POLL * 2);
        // Read before the removal, as above.
        let held_for = from.elapsed();
        std::fs::remove_file(&path).expect("done");
        assert_eq!(waiting.try_recv().ok(), None, "told twice");
        (waiter.join().expect("waiter"), seen, held_for)
    });
    assert_eq!(seen, since);
    let waited = result.expect("waited").expect("a wait");
    assert_eq!(waited.since, since);
    assert_eq!(waited.pid, 7);
    assert!(waited.waited >= held_for, "{waited:?} {held_for:?}");
    // A lock with no live playbook: no wait, nothing told.
    backup_file(dir.path(), SystemTime::now());
    let none = wait_for_backup_with(dir.path(), &cancel, |_| panic!("told"), || None).expect("ok");
    assert_eq!(none, None);
}

#[test]
fn a_cancelled_backup_wait_is_interrupted() {
    let dir = tempfile::tempdir().expect("dir");
    let path = backup_file(dir.path(), SystemTime::now());
    let cancel = token();
    let (told, waiting) = std::sync::mpsc::channel();
    let result = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            wait_for_backup_with(
                dir.path(),
                &cancel,
                |_| {
                    let _ = told.send(());
                },
                || Some(7),
            )
        });
        waiting.recv().expect("told");
        cancel.cancel();
        waiter.join().expect("waiter")
    });
    assert!(matches!(result, Err(LockError::Interrupted)), "{result:?}");
    assert!(path.exists(), "sb never touches Saltbox's file");
}

#[test]
fn the_backup_line_names_its_start() {
    assert_eq!(
        backup_waiting_line("2026-11-18 03:00:12 CET"),
        "a Saltbox backup is running (since 2026-11-18 03:00:12 CET); waiting… (Ctrl-C to give up)"
    );
}

#[test]
fn a_record_parses_only_as_sb_writes_it() {
    let holder = Holder {
        pid: 1234,
        command: "sb install".to_owned(),
    };
    assert_eq!(Holder::parse(holder.record().as_bytes()), Some(holder));
    for record in [
        "",
        "1234",
        "1234\n",
        "x\nsb install\n",
        "1234\n\n",
        "-1\nsb\n",
    ] {
        assert_eq!(Holder::parse(record.as_bytes()), None, "{record:?}");
    }
    assert_eq!(Holder::parse(b"\xff\nsb\n"), None);
}

#[test]
fn the_waiting_line_names_the_holder_when_known() {
    let holder = Holder {
        pid: 1234,
        command: "sb install".to_owned(),
    };
    assert_eq!(
        waiting_line(Some(&holder)),
        "another sb command is running (sb install, pid 1234); waiting… (Ctrl-C to give up)"
    );
    assert_eq!(
        waiting_line(None),
        "another sb command is running; waiting… (Ctrl-C to give up)"
    );
}

#[test]
fn the_ancestors_are_this_process_and_its_parents() {
    let own = std::process::id();
    let found = ancestor_pids(own);
    assert_eq!(found.first(), Some(&own));
    assert!(found.contains(&std::os::unix::process::parent_id()));
    assert!(!found.contains(&1));
    assert_eq!(ancestor_pids(1), Vec::<u32>::new());
    assert_eq!(ancestor_pids(0), Vec::<u32>::new());
}

#[cfg(feature = "testing")]
#[test]
fn the_directory_is_run_sb_unless_a_test_build_moves_it() {
    // Read-only on the variable: a test that set it would race the
    // others in this binary.
    if std::env::var_os(DIR_VAR).is_none_or(|dir| dir.is_empty()) {
        assert_eq!(dir(), PathBuf::from(DIR));
    }
}
