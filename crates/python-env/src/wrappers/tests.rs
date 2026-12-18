use super::*;

/// sb-go's wrapper for `ansible-lint`, byte for byte
/// (wrappers.go:75-86 with layout.AnsibleVenvPath).
const SB_GO_ANSIBLE_LINT: &str = "#!/bin/sh\n\
    # Managed by sb-go Saltbox venv\n\
    venv_bin=$(/usr/bin/readlink -f /srv/ansible/venv/bin) || exit 1\n\
    PATH=\"${venv_bin}${PATH:+:${PATH}}\"\n\
    export PATH\n\
    exec /srv/ansible/venv/bin/ansible-lint \"$@\"\n";

#[test]
fn the_wrapper_is_sb_gos_byte_for_byte() {
    assert_eq!(
        content(&Layout::saltbox(), "ansible-lint"),
        SB_GO_ANSIBLE_LINT
    );
}

fn tree() -> (tempfile::TempDir, Layout) {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    std::fs::create_dir_all(&layout.wrappers).expect("bin");
    (dir, layout)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// Each wrapper is written under cli-core's fork lock: never while a
/// child starts, which would inherit its write handle (ETXTBSY when
/// sb runs ansible-playbook through it).
#[test]
fn a_wrapper_is_not_written_while_a_child_starts() {
    let (_dir, layout) = tree();
    let layout = sb_cli_core::testing::waits_for_a_fork(move || {
        write_all(&layout, &names(&["ansible"])).map(|()| layout)
    })
    .expect("written");
    let text = std::fs::read_to_string(layout.wrappers.join("ansible")).expect("wrapper");
    assert_eq!(text, content(&layout, "ansible"));
}

#[test]
fn wrappers_are_written_0755_over_the_old_ones() {
    let (_dir, layout) = tree();
    let path = layout.wrappers.join("ansible");
    std::fs::write(&path, "old").expect("old");
    write_all(&layout, &names(&["ansible", "certbot"])).expect("written");
    for name in ["ansible", "certbot"] {
        let path = layout.wrappers.join(name);
        let text = std::fs::read_to_string(&path).expect("wrapper");
        assert_eq!(text, content(&layout, name));
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o7777, 0o755);
    }
    // No temporary file left beside them.
    let left: Vec<_> = std::fs::read_dir(&layout.wrappers)
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

/// The entries of the wrapper directory: each name with its bytes (a
/// link's target, a directory's as none) and inode.
fn entries(layout: &Layout) -> Vec<(String, Option<Vec<u8>>, u64)> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::MetadataExt as _;
    let mut found: Vec<_> = std::fs::read_dir(&layout.wrappers)
        .expect("list")
        .map(|entry| {
            let entry = entry.expect("entry");
            let meta = entry.metadata().expect("meta");
            let bytes = if meta.is_symlink() {
                let target = std::fs::read_link(entry.path()).expect("link");
                Some(target.as_os_str().as_bytes().to_vec())
            } else {
                (!meta.is_dir()).then(|| std::fs::read(entry.path()).expect("read"))
            };
            (
                entry.file_name().to_string_lossy().into_owned(),
                bytes,
                meta.ino(),
            )
        })
        .collect();
    found.sort();
    found
}

/// A rename that fails at the last wrapper puts every earlier one
/// back: a replaced wrapper is the same file again, byte for byte, and
/// a new one is gone; no temporary file or copy is left.
#[test]
fn a_failure_at_the_last_wrapper_puts_every_earlier_one_back() {
    let (_dir, layout) = tree();
    std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
    std::fs::write(layout.wrappers.join("certbot"), "old certbot").expect("old");
    let before = entries(&layout);
    let set = names(&["ansible", "ansible-new", "certbot"]);
    let mut renamed = Vec::new();
    let err = publish_with(&layout, &set, |temporary, path| {
        if path.ends_with("certbot") {
            // Every earlier wrapper is in place, new, at this point.
            for name in ["ansible", "ansible-new"] {
                let text = std::fs::read_to_string(layout.wrappers.join(name)).expect("new");
                assert_eq!(text, content(&layout, name));
            }
            return Err(io::Error::from_raw_os_error(28));
        }
        renamed.push(path.to_path_buf());
        temporary.persist(path).map_err(|err| err.error)
    })
    .expect_err("no space");
    assert_eq!(renamed.len(), 2);
    let path = layout.wrappers.join("certbot");
    assert_eq!(
        err.to_string(),
        format!(
            "activate wrapper {}: No space left on device (os error 28)",
            path.display()
        )
    );
    assert_eq!(entries(&layout), before);
}

/// A directory at the last wrapper's path stops the set before any
/// wrapper is replaced.
#[test]
fn a_directory_at_the_last_wrapper_replaces_none() {
    let (_dir, layout) = tree();
    std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
    std::fs::create_dir(layout.wrappers.join("certbot")).expect("dir");
    let before = entries(&layout);
    let err = write_all(&layout, &names(&["ansible", "certbot"])).expect_err("a directory");
    assert!(
        matches!(&err, WrapperError::Activate { path, cause }
            if path.ends_with("certbot") && cause.raw_os_error() == Some(21)),
        "{err:?}"
    );
    assert_eq!(entries(&layout), before);
}

/// A set rolled back after it was put in place (the activation
/// failed) is the old one again; a committed one leaves no copy.
#[test]
fn a_published_set_rolls_back_or_commits() {
    let (_dir, layout) = tree();
    std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
    std::os::unix::fs::symlink("elsewhere", layout.wrappers.join("certbot")).expect("link");
    let before = entries(&layout);
    let set = names(&["ansible", "certbot", "ansible-new"]);
    publish(&layout, &set)
        .expect("published")
        .rollback()
        .expect("all put back");
    assert_eq!(entries(&layout), before);
    publish(&layout, &set).expect("published").commit();
    let after = entries(&layout);
    assert_eq!(after.len(), 3, "{after:?}");
    for (name, bytes, _) in after {
        assert_eq!(bytes, Some(content(&layout, &name).into_bytes()), "{name}");
    }
}

/// This thread's log records, written by the one global subscriber
/// [`capture`] installs.
struct ThreadCapture;

thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
}

impl io::Write for ThreadCapture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        CAPTURE.with_borrow_mut(|buffer| {
            if let Some(buffer) = buffer {
                buffer.extend_from_slice(bytes);
            }
        });
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs `body` with this thread's log records captured, and returns
/// its result with their text, as sb-host's apt sources tests do: one
/// global subscriber for the test binary, installed once
/// (<https://docs.rs/tracing/0.1.44/tracing/subscriber/fn.set_global_default.html>),
/// because callsite interest is process-wide and a scoped one can
/// miss records another thread's test cached as "never"
/// (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).
/// No other test in this binary installs a subscriber.
fn capture<T>(body: impl FnOnce() -> T) -> (T, String) {
    static GLOBAL: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    GLOBAL.get_or_init(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_writer(|| ThreadCapture)
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("the only global subscriber");
    });
    CAPTURE.set(Some(Vec::new()));
    let result = body();
    let bytes = CAPTURE.take().unwrap_or_default();
    (result, String::from_utf8_lossy(&bytes).into_owned())
}

/// The `.sb-wrapper-*` entries in the wrapper directory.
fn leftovers(layout: &Layout) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(&layout.wrappers)
        .expect("list")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".sb-wrapper-"))
        })
        .collect();
    found.sort();
    found
}

/// A wrapper that can't be put back keeps its old copy, and the
/// error names both the first failure and the wrapper left out, with
/// where its copy is.
#[test]
fn a_wrapper_that_cant_be_put_back_keeps_its_copy_and_is_in_the_error() {
    let (_dir, layout) = tree();
    let ansible = layout.wrappers.join("ansible");
    std::fs::write(&ansible, "old ansible").expect("old");
    let set = names(&["ansible", "certbot"]);
    let err = publish_with(&layout, &set, |temporary, path| {
        if path.ends_with("certbot") {
            // The new ansible wrapper turned into a folder with an
            // entry: the rename back can't replace it.
            std::fs::remove_file(&ansible).expect("rm");
            std::fs::create_dir(&ansible).expect("dir");
            std::fs::write(ansible.join("inside"), "x").expect("inside");
            return Err(io::Error::from_raw_os_error(28));
        }
        temporary.persist(path).map_err(|err| err.error)
    })
    .expect_err("no space");
    let left = leftovers(&layout);
    assert_eq!(left.len(), 1, "the old copy stays: {left:?}");
    assert_eq!(std::fs::read(&left[0]).expect("copy"), b"old ansible");
    let text = err.to_string();
    let certbot = layout.wrappers.join("certbot");
    assert!(
        text.starts_with(&format!(
            "activate wrapper {}: No space left on device (os error 28); could not put back {}: ",
            certbot.display(),
            ansible.display()
        )),
        "{text}"
    );
    assert!(
        text.ends_with(&format!("; its old copy is kept at {}", left[0].display())),
        "{text}"
    );
}

/// A copy commit can't remove is named in the run log (an implicit
/// drop removes the copies too, but says nothing).
#[test]
fn a_copy_commit_cant_remove_is_logged() {
    let (_dir, layout) = tree();
    std::fs::write(layout.wrappers.join("ansible"), "old ansible").expect("old");
    let published = publish(&layout, &names(&["ansible"])).expect("published");
    let copies = leftovers(&layout);
    assert_eq!(copies.len(), 1, "{copies:?}");
    std::fs::remove_file(&copies[0]).expect("rm copy");
    let ((), log) = capture(|| published.commit());
    assert!(
        log.contains("could not remove an old wrapper's copy")
            && log.contains(&copies[0].display().to_string()),
        "{log}"
    );
}

/// A wrapper path that can't be looked up (a name too long for the
/// filesystem) stops the set before any rename.
#[test]
fn a_wrapper_that_cant_be_looked_up_stops_the_set_before_any_rename() {
    let (_dir, layout) = tree();
    let long = format!("ansible{}", "x".repeat(300));
    let mut renames = 0;
    let err = publish_with(&layout, &names(&["ansible", &long]), |temporary, path| {
        renames += 1;
        temporary.persist(path).map_err(|err| err.error)
    })
    .expect_err("too long");
    assert_eq!(renames, 0);
    assert!(
        matches!(&err, WrapperError::Activate { cause, .. } if cause.raw_os_error() == Some(36)),
        "ENAMETOOLONG: {err:?}"
    );
    assert_eq!(leftovers(&layout), Vec::<PathBuf>::new());
}

/// `.sb-wrapper-*` entries a crash left between renames are removed
/// at the next publish, each logged; nothing else in the folder is.
#[test]
fn a_crashs_leftovers_are_swept_at_the_next_publish() {
    let (_dir, layout) = tree();
    let temporary = layout.wrappers.join(".sb-wrapper-AbC123");
    let copy = layout.wrappers.join(".sb-wrapper-xYz789");
    std::fs::write(&temporary, "half a wrapper").expect("temporary");
    std::fs::write(&copy, "old ansible").expect("copy");
    let other = layout.wrappers.join(".sb-other");
    std::fs::write(&other, "mine").expect("other");
    let (written, log) = capture(|| write_all(&layout, &names(&["ansible"])));
    written.expect("written");
    assert_eq!(leftovers(&layout), Vec::<PathBuf>::new());
    assert!(other.exists());
    for path in [&temporary, &copy] {
        assert!(
            log.contains("removed a leftover wrapper file")
                && log.contains(&path.display().to_string()),
            "{log}"
        );
    }
}

#[test]
fn an_unsafe_name_is_refused() {
    let (_dir, layout) = tree();
    for bad in [
        "../ansible",
        "a/b",
        "ansible\nx",
        "ansible\r",
        "",
        ".",
        "..",
    ] {
        let err = write_all(&layout, &names(&[bad])).expect_err(bad);
        assert_eq!(err.to_string(), format!("unsafe venv command name {bad:?}"));
    }
}

/// A name that isn't a venv command's (`ansible*`, `certbot` or
/// `apprise`, of letters, digits, `.`, `_` and `-`) is refused before
/// anything is written or removed: the wrapper's `exec` line holds it
/// unquoted, and the folder holds other programs (sb's, uv's).
#[test]
fn a_name_outside_the_venvs_commands_is_refused() {
    let (_dir, layout) = tree();
    let sb = layout.wrappers.join("sb");
    std::fs::write(&sb, HEADER).expect("sb");
    for bad in [
        "ansible;id",
        "ansible$(id)",
        "ansible foo",
        "ansible'x",
        "ansible*",
        "sb",
        "uv",
        "certbot2",
    ] {
        let err = write_all(&layout, &names(&["ansible", bad])).expect_err(bad);
        assert!(
            matches!(&err, WrapperError::UnsafeName(name) if name == bad),
            "{bad}: {err:?}"
        );
        let err = remove_stale(&layout, &names(&[bad]), &[]).expect_err(bad);
        assert!(
            matches!(&err, WrapperError::UnsafeName(name) if name == bad),
            "{bad}: {err:?}"
        );
    }
    assert_eq!(std::fs::read(&sb).expect("sb"), HEADER.as_bytes());
    assert!(!layout.wrappers.join("ansible").exists());
}

/// sb-go's `TestStaleWrapperCleanupOnlyUsesPreviousManifest` and
/// `TestManagedWrapperDetectionRequiresExactHeader`: only a wrapper the
/// previous manifest listed, the new one doesn't, and that starts with
/// the exact header goes.
#[test]
fn only_managed_stale_wrappers_are_removed() {
    let (_dir, layout) = tree();
    write_all(&layout, &names(&["ansible-current", "ansible-stale"])).expect("written");
    let user_script = layout.wrappers.join("ansible-lint");
    std::fs::write(&user_script, "#!/bin/sh\necho mine\n").expect("user script");
    let binary = layout.wrappers.join("ansible-binary");
    let mut bytes = b"\x7fELF compiled program data: ".to_vec();
    bytes.extend_from_slice(HEADER.as_bytes());
    std::fs::write(&binary, bytes).expect("binary");
    let short = layout.wrappers.join("ansible-short");
    std::fs::write(&short, "#!/bin/sh\n").expect("short");
    let previous = names(&[
        "ansible-current",
        "ansible-stale",
        "ansible-lint",
        "ansible-binary",
        "ansible-short",
        "ansible-absent",
    ]);
    remove_stale(&layout, &previous, &names(&["ansible-current"])).expect("removed");
    assert!(layout.wrappers.join("ansible-current").exists());
    assert!(!layout.wrappers.join("ansible-stale").exists());
    assert!(user_script.exists(), "a user's own script stays");
    assert!(binary.exists());
    assert!(short.exists());
}

#[test]
fn errors_name_the_wrapper() {
    let (dir, layout) = tree();
    std::fs::remove_dir(&layout.wrappers).expect("rm bin");
    let err = write_all(&layout, &names(&["ansible"])).expect_err("no dir");
    let path = layout.wrappers.join("ansible");
    assert!(
        err.to_string()
            .starts_with(&format!("create wrapper for {}: ", path.display())),
        "{err}"
    );
    drop(dir);
}

/// The folder's sync after the renames failing (here the folder is
/// gone by then) is the set's failure, naming the folder, and the set
/// is put back; what couldn't be is named beside it.
#[test]
fn a_folder_that_cant_be_synced_fails_the_set() {
    let (dir, layout) = tree();
    let moved = dir.path().join("moved");
    let result = publish_with(&layout, &names(&["ansible"]), |temporary, path| {
        temporary.persist(path).map_err(|err| err.error)?;
        std::fs::rename(&layout.wrappers, &moved)
    });
    let Err(WrapperError::NotRestored { failed, restore }) = result else {
        panic!("the folder's sync didn't fail the set");
    };
    assert!(
        matches!(&*failed, WrapperError::Activate { path, .. } if *path == layout.wrappers),
        "{failed:?}"
    );
    let wrapper = layout.wrappers.join("ansible");
    assert!(
        restore.contains(&wrapper.display().to_string()),
        "{restore}"
    );
}

/// A stale name that is a link (here to itself) isn't sb's wrapper:
/// it is never opened through, and stays.
#[test]
fn a_stale_link_to_itself_stays() {
    let (_dir, layout) = tree();
    let path = layout.wrappers.join("ansible");
    std::os::unix::fs::symlink(&path, &path).expect("a loop");
    remove_stale(&layout, &names(&["ansible"]), &[]).expect("left alone");
    assert!(path.symlink_metadata().is_ok(), "it stays");
}

/// A stale name that is a link to a managed wrapper isn't sb's
/// wrapper and stays, as does the wrapper it names; a FIFO is the
/// wrapper's read error at once, never waited on, and stays.
#[test]
fn a_stale_link_stays_and_a_fifo_is_its_error_without_blocking() {
    let (_dir, layout) = tree();
    write_all(&layout, &names(&["ansible-real"])).expect("written");
    let real = layout.wrappers.join("ansible-real");
    let link = layout.wrappers.join("ansible-link");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    let fifo = layout.wrappers.join("ansible-fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("mkfifo");
    remove_stale(&layout, &names(&["ansible-link"]), &[]).expect("left alone");
    assert!(link.symlink_metadata().is_ok(), "the link stays");
    assert!(real.exists(), "the linked wrapper stays");
    let stale_layout = layout.clone();
    let (sent, received) = std::sync::mpsc::channel();
    let _remover = std::thread::spawn(move || {
        let _ = sent.send(remove_stale(&stale_layout, &names(&["ansible-fifo"]), &[]));
    });
    let removed = received
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the check ended without blocking");
    let err = removed.expect_err("refused");
    assert!(
        matches!(&err, WrapperError::Inspect { path: named, .. } if *named == fifo),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .starts_with(&format!("read wrapper {}: ", fifo.display())),
        "{err}"
    );
    assert!(fifo.symlink_metadata().is_ok(), "the FIFO stays");
}

/// A directory where a wrapper goes is never replaced, and isn't read
/// as a stale wrapper: each is the wrapper's error, naming it; the
/// directory stays, and no temporary file is left beside it.
#[test]
fn a_directory_at_a_wrappers_path_is_its_error() {
    let (dir, layout) = tree();
    let path = layout.wrappers.join("ansible");
    std::fs::create_dir(&path).expect("dir");
    std::fs::write(path.join("inside"), "x").expect("inside");
    let err = write_all(&layout, &names(&["ansible"])).expect_err("a directory");
    assert!(
        err.to_string()
            .starts_with(&format!("activate wrapper {}: ", path.display())),
        "{err}"
    );
    let err = remove_stale(&layout, &names(&["ansible"]), &[]).expect_err("a directory");
    assert!(
        err.to_string()
            .starts_with(&format!("read wrapper {}: ", path.display())),
        "{err}"
    );
    assert!(path.join("inside").exists());
    // The new wrapper's temporary file went with the failure.
    let left: Vec<String> = std::fs::read_dir(&layout.wrappers)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with(".sb-wrapper-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
    drop(dir);
}

/// Unchanged 0755 regular wrappers are skipped without temp files or
/// renames, while wrong permissions or symlinks are still replaced.
#[test]
fn unchanged_wrappers_skip_rewrite_but_wrong_mode_or_symlink_replaces() {
    use std::os::unix::fs::MetadataExt as _;

    let (_dir, layout) = tree();
    let set = names(&["ansible", "certbot"]);
    write_all(&layout, &set).expect("initial");
    let ansible = layout.wrappers.join("ansible");
    let ino = std::fs::symlink_metadata(&ansible).expect("meta").ino();

    let mut renames = 0;
    let published = publish_with(&layout, &set, |temporary, path| {
        renames += 1;
        temporary.persist(path).map_err(|err| err.error)
    })
    .expect("skip unchanged");
    published.commit();
    assert_eq!(renames, 0);
    assert_eq!(
        std::fs::symlink_metadata(&ansible).expect("meta").ino(),
        ino
    );

    // Wrong mode forces a replacement back to 0755.
    std::fs::set_permissions(&ansible, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let published = publish_with(&layout, &set, |temporary, path| {
        renames += 1;
        temporary.persist(path).map_err(|err| err.error)
    })
    .expect("fix mode");
    published.commit();
    assert_eq!(renames, 1);
    assert_eq!(
        std::fs::symlink_metadata(&ansible)
            .expect("meta")
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );

    // A symlink pointing to identical content is replaced with a regular file.
    let target = layout.wrappers.join("target-wrapper");
    std::fs::write(&target, content(&layout, "certbot")).expect("target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let certbot = layout.wrappers.join("certbot");
    std::fs::remove_file(&certbot).expect("rm");
    std::os::unix::fs::symlink(&target, &certbot).expect("symlink");
    write_all(&layout, &set).expect("replace link");
    assert!(
        std::fs::symlink_metadata(&certbot)
            .expect("meta")
            .file_type()
            .is_file()
    );
}
