use std::os::unix::fs::symlink;

use super::*;

/// RECORD's digest of `bytes`: sha256, urlsafe base64, no padding.
fn digest(bytes: &[u8]) -> String {
    let sha = sb_release::sha256_reader(bytes).expect("digest");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha)
}

/// A venv with one wheel `pkg` whose RECORD lists a module, a
/// script in `bin/` (as `../../../bin/tool`), a name with a comma
/// (quoted, as Python's csv writes it), RECORD itself without a
/// digest and a `.pyc` without one.
fn venv() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let venv = dir.path().join("venv");
    let site = venv.join("lib/python3.12/site-packages");
    std::fs::create_dir_all(site.join("pkg/__pycache__")).expect("pkg");
    std::fs::create_dir_all(site.join("pkg-1.0.dist-info")).expect("dist-info");
    std::fs::create_dir_all(venv.join("bin")).expect("bin");
    let files: [(&str, PathBuf, &[u8]); 3] = [
        (
            "pkg/__init__.py",
            site.join("pkg/__init__.py"),
            b"VALUE = 1\n",
        ),
        ("../../../bin/tool", venv.join("bin/tool"), b"#!/bin/sh\n"),
        ("\"pkg/a,b.py\"", site.join("pkg/a,b.py"), b"x = 2\n"),
    ];
    let mut record = String::new();
    for (name, path, bytes) in files {
        std::fs::write(&path, bytes).expect("file");
        let row = format!("{name},sha256={},{}\n", digest(bytes), bytes.len());
        record.push_str(&row);
    }
    std::fs::write(site.join("pkg/__pycache__/x.pyc"), b"pyc").expect("pyc");
    record.push_str("pkg/__pycache__/x.pyc,,\npkg-1.0.dist-info/RECORD,,\n");
    std::fs::write(site.join("pkg-1.0.dist-info/RECORD"), record).expect("record");
    (dir, venv, site)
}

fn token() -> CancellationToken {
    CancellationToken::new()
}

#[test]
fn a_clean_venv_has_every_digest_checked() {
    let (_dir, venv, _) = venv();
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(
        found,
        Findings {
            checked: 3,
            ..Findings::default()
        }
    );
    assert!(!found.damaged());
}

#[test]
fn a_poisoned_a_resized_and_a_missing_file_are_found() {
    let (_dir, venv, site) = venv();
    // The same size, one byte changed.
    std::fs::write(site.join("pkg/__init__.py"), b"VALUE = 2\n").expect("poison");
    // A size change only shows in the size.
    std::fs::write(venv.join("bin/tool"), b"#!/bin/sh\n\n").expect("grow");
    std::fs::remove_file(site.join("pkg/a,b.py")).expect("rm");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.checked, 2);
    assert_eq!(
        found.bad,
        [venv.join("bin/tool"), site.join("pkg/__init__.py")]
    );
    assert_eq!(found.missing, [site.join("pkg/a,b.py")]);
    assert!(found.damaged());
}

#[test]
fn a_link_or_a_fifo_where_a_file_was_is_bad_and_never_followed() {
    let (dir, venv, site) = venv();
    let outside = dir.path().join("outside.py");
    std::fs::write(&outside, b"VALUE = 1\n").expect("outside");
    std::fs::remove_file(site.join("pkg/__init__.py")).expect("rm");
    symlink(&outside, site.join("pkg/__init__.py")).expect("link");
    std::fs::remove_file(venv.join("bin/tool")).expect("rm");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        venv.join("bin/tool"),
        rustix::fs::FileType::Fifo,
        Mode::from_raw_mode(0o644),
        0,
    )
    .expect("fifo");
    // A FIFO with no writer: opened without blocking, refused.
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(
        found.bad,
        [venv.join("bin/tool"), site.join("pkg/__init__.py")]
    );
}

#[test]
fn a_row_outside_the_venv_or_with_a_broken_digest_is_bad() {
    let (dir, venv, site) = venv();
    let record = site.join("pkg-1.0.dist-info/RECORD");
    let mut text = std::fs::read_to_string(&record).expect("record");
    text.push_str("../../../../escape.py,sha256=AAAA,1\npkg/odd.py,sha256=!!,1\n");
    std::fs::write(&record, text).expect("record");
    std::fs::write(dir.path().join("escape.py"), "x").expect("escape");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.checked, 3);
    assert_eq!(
        found.bad,
        // The row's own path, unresolved: what RECORD said.
        [site.join("../../../../escape.py"), site.join("pkg/odd.py")]
    );
}

#[test]
fn a_venv_without_site_packages_or_a_record_is_damaged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let found = packages(dir.path(), &token()).expect("checked");
    assert_eq!(found.missing, [dir.path().join("lib")]);
    let (_dir, venv, site) = venv();
    std::fs::remove_file(site.join("pkg-1.0.dist-info/RECORD")).expect("rm");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.missing, [site.join("pkg-1.0.dist-info/RECORD")]);
}

/// A directory link on the way to a listed file is refused, whatever
/// it points at: root never opens through it (`RESOLVE_NO_SYMLINKS`).
#[test]
fn a_link_on_the_way_to_a_file_is_bad_and_never_followed() {
    let (dir, venv, site) = venv();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).expect("outside");
    std::fs::write(outside.join("mod.py"), b"VALUE = 1\n").expect("module");
    symlink(&outside, site.join("evil")).expect("link");
    let record = site.join("pkg-1.0.dist-info/RECORD");
    let mut text = std::fs::read_to_string(&record).expect("record");
    let row = format!("evil/mod.py,sha256={},10\n", digest(b"VALUE = 1\n"));
    text.push_str(&row);
    std::fs::write(&record, text).expect("record");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.checked, 3);
    assert_eq!(found.bad, [site.join("evil/mod.py")]);
}

/// A hashed row without a size, and a RECORD past the cap, are bad:
/// neither is read without bound.
#[test]
fn a_row_without_a_size_or_an_oversized_record_is_bad() {
    let (_dir, venv, site) = venv();
    let record = site.join("pkg-1.0.dist-info/RECORD");
    let mut text = std::fs::read_to_string(&record).expect("record");
    let row = format!("pkg/__init__.py,sha256={},\n", digest(b"VALUE = 1\n"));
    text.push_str(&row);
    std::fs::write(&record, &text).expect("record");
    let found = packages(&venv, &token()).expect("checked");
    // The same path with no size: bad; the sized row still checks.
    assert_eq!(found.bad, [site.join("pkg/__init__.py")]);
    std::fs::File::options()
        .write(true)
        .open(&record)
        .expect("record")
        .set_len(RECORD_CAP + 1)
        .expect("sparse");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.bad, [record]);
    assert_eq!(found.checked, 0);
}

/// Two RECORDs listing one file with different digests (the later
/// wheel's bytes on disk): not checked, not damage; agreeing rows are
/// one file.
#[test]
fn rows_that_disagree_are_set_apart_and_agreeing_ones_counted_once() {
    let (_dir, venv, site) = venv();
    std::fs::create_dir(site.join("other-2.0.dist-info")).expect("dist-info");
    let rows = format!(
        "pkg/__init__.py,sha256={},10\npkg/a,b.py,sha256={},6\n",
        digest(b"VALUE = 9\n"),
        digest(b"x = 2\n")
    )
    .replace("pkg/a,b.py", "\"pkg/a,b.py\"");
    std::fs::write(site.join("other-2.0.dist-info/RECORD"), rows).expect("record");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.conflicting, [site.join("pkg/__init__.py")]);
    assert_eq!(found.checked, 2);
    assert!(!found.damaged());
}

/// Every list reported is in `PathBuf`'s order, whose `pkg/z.py`
/// comes before `pkg.d/a.py` (components), where their bytes are the
/// other way round: the same lists as when the rows were ordered by
/// `PathBuf`.
#[test]
fn the_lists_keep_paths_order_not_bytes() {
    let (_dir, venv, site) = venv();
    let names = ["pkg.d/a.py", "pkg/z.py", "pkg.d/b.py", "pkg/y.py"];
    let rows = |bytes: &[u8]| -> String {
        let hash = digest(bytes);
        let rows = names.map(|name| format!("{name},sha256={hash},1\n"));
        rows.concat()
    };
    let (first, second) = (rows(b"1"), rows(b"2"));
    // Missing: listed once each, in the first RECORD.
    let record = site.join("pkg-1.0.dist-info/RECORD");
    let mut text = std::fs::read_to_string(&record).expect("record");
    text.push_str(&first);
    std::fs::write(&record, &text).expect("record");
    let found = packages(&venv, &token()).expect("checked");
    let expected: Vec<PathBuf> = ["pkg/y.py", "pkg/z.py", "pkg.d/a.py", "pkg.d/b.py"]
        .iter()
        .map(|name| site.join(name))
        .collect();
    assert_eq!(found.missing, expected);
    // Conflicting: a second RECORD disagreeing on each.
    std::fs::create_dir(site.join("other-2.0.dist-info")).expect("dist-info");
    std::fs::write(site.join("other-2.0.dist-info/RECORD"), second).expect("record");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.conflicting, expected);
    assert_eq!(found.missing, [] as [PathBuf; 0]);
    assert_eq!(found.checked, 3);
}

/// A venv whose `lib` is a link isn't listed through it: its
/// packages count as missing.
#[test]
fn a_linked_lib_is_not_followed() {
    let (dir, venv, _) = venv();
    let moved = dir.path().join("lib-elsewhere");
    std::fs::rename(venv.join("lib"), &moved).expect("move");
    symlink(&moved, venv.join("lib")).expect("link");
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.missing, [venv.join("lib")]);
    assert_eq!(found.checked, 0);
}

/// A linked `lib` whose target holds a valid wheel is refused before
/// it is listed: its target directory is never opened, which inotify
/// would report as `IN_OPEN` on the target
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/inotify/index.html>).
#[test]
fn a_linked_lib_is_never_opened() {
    use rustix::fs::inotify;
    let (dir, venv, _) = venv();
    let moved = dir.path().join("lib-elsewhere");
    std::fs::rename(venv.join("lib"), &moved).expect("move");
    symlink(&moved, venv.join("lib")).expect("link");
    let watcher = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
        .expect("inotify");
    inotify::add_watch(&watcher, &moved, inotify::WatchFlags::OPEN).expect("watch");
    assert_eq!(site_packages(&venv), [] as [PathBuf; 0]);
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.checked, 0);
    let mut buf = [std::mem::MaybeUninit::uninit(); 1024];
    let mut events = inotify::Reader::new(&watcher, &mut buf);
    let mut opened = Vec::new();
    loop {
        match events.next() {
            Ok(event) => opened.push(format!("{:?}", event.events())),
            Err(rustix::io::Errno::AGAIN) => break,
            Err(err) => panic!("inotify read: {err}"),
        }
    }
    assert_eq!(opened, [] as [String; 0], "the linked lib was opened");
    // The watch works: opening the target itself is reported.
    drop(std::fs::read_dir(&moved).expect("list"));
    let mut buf = [std::mem::MaybeUninit::uninit(); 1024];
    let mut events = inotify::Reader::new(&watcher, &mut buf);
    let event = events.next().expect("an open event");
    assert!(event.events().contains(inotify::ReadFlags::OPEN));
}

#[test]
fn a_cancelled_check_is_interrupted() {
    let (_dir, venv, _) = venv();
    let token = token();
    token.cancel();
    assert_eq!(packages(&venv, &token), Err(Interrupted));
}

/// A Python release: a file, a link, a `__pycache__` and a `.pyc`.
fn release() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let release = dir.path().join("releases/python-3-12-15-x");
    let lib = release.join("cpython/lib/python3.12");
    std::fs::create_dir_all(lib.join("__pycache__")).expect("lib");
    std::fs::create_dir_all(release.join("cpython/bin")).expect("bin");
    std::fs::write(lib.join("smtplib.py"), "import socket\n").expect("smtplib");
    std::fs::write(release.join("cpython/bin/python3.12"), "elf").expect("python");
    symlink("python3.12", release.join("cpython/bin/python3")).expect("link");
    std::fs::write(lib.join("__pycache__/smtplib.pyc"), "pyc").expect("pyc");
    std::fs::write(lib.join("loose.pyc"), "pyc").expect("pyc");
    let manifest = dir.path().join("manifests/python-3-12-15-x.json");
    (dir, release, manifest)
}

fn me() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[test]
fn a_release_manifest_is_written_0644_and_checks_clean() {
    let (_dir, release, manifest) = release();
    assert_eq!(
        write_release_manifest(&release, &manifest, me()).expect("written"),
        2
    );
    let mode = |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(&manifest), 0o644);
    assert_eq!(mode(manifest.parent().expect("dir")), 0o755);
    // Python's own bytecode may change: it isn't listed.
    std::fs::write(release.join("cpython/lib/python3.12/loose.pyc"), "new").expect("pyc");
    let checked = check_release(&release, &manifest, me(), &token()).expect("checked");
    assert_eq!(
        checked,
        ReleaseCheck::Checked(Findings {
            checked: 3,
            ..Findings::default()
        })
    );
}

/// The release swapped for an empty tree once it is held: the
/// manifest still lists the held release's files, not the swapped-in
/// tree's (none).
#[test]
fn a_release_swapped_after_it_is_held_is_listed_from_the_held_one() {
    let (dir, release, manifest) = release();
    let root = open_root(&release).expect("held");
    std::fs::rename(&release, dir.path().join("moved")).expect("move");
    std::fs::create_dir(&release).expect("empty release");
    assert_eq!(write_held(&root, &release, &manifest).expect("written"), 2);
    let text = std::fs::read_to_string(&manifest).expect("manifest");
    let written: ReleaseManifest = serde_json::from_str(&text).expect("json");
    assert_eq!(
        written.files.keys().collect::<Vec<_>>(),
        [
            "cpython/bin/python3.12",
            "cpython/lib/python3.12/smtplib.py"
        ]
    );
    assert_eq!(
        written.links,
        BTreeMap::from([("cpython/bin/python3".to_owned(), "python3.12".to_owned())])
    );
}

#[test]
fn a_changed_stdlib_file_a_missing_one_and_a_moved_link_are_found() {
    let (_dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    let lib = release.join("cpython/lib/python3.12");
    std::fs::write(lib.join("smtplib.py"), "import sockex\n").expect("poison");
    std::fs::remove_file(release.join("cpython/bin/python3.12")).expect("rm");
    std::fs::remove_file(release.join("cpython/bin/python3")).expect("rm");
    symlink("/bin/sh", release.join("cpython/bin/python3")).expect("link");
    let ReleaseCheck::Checked(found) =
        check_release(&release, &manifest, me(), &token()).expect("checked")
    else {
        panic!("not checked");
    };
    assert_eq!(
        found.bad,
        [release.join("cpython/bin/python3"), lib.join("smtplib.py")]
    );
    assert_eq!(found.missing, [release.join("cpython/bin/python3.12")]);
    // The changed file and the moved link were read; the missing file
    // wasn't.
    assert_eq!(found.checked, 2);
}

/// A release removed after its manifest was written is one missing
/// path, the release itself; nothing beneath it is opened.
#[test]
fn a_release_gone_since_its_manifest_is_missing() {
    let (_dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    std::fs::remove_dir_all(&release).expect("rm");
    assert_eq!(
        check_release(&release, &manifest, me(), &token()),
        Ok(ReleaseCheck::Checked(Findings {
            missing: vec![release.clone()],
            ..Findings::default()
        }))
    );
}

/// A file where the manifest has a link is bad, and a link that is
/// gone is missing: the link's kind is checked, not only its target.
#[test]
fn a_link_turned_into_a_file_is_bad_and_a_removed_one_missing() {
    let (_dir, release, manifest) = release();
    let bin = release.join("cpython/bin");
    symlink("python3.12", bin.join("python")).expect("link");
    write_release_manifest(&release, &manifest, me()).expect("written");
    std::fs::remove_file(bin.join("python3")).expect("rm");
    std::fs::write(bin.join("python3"), "elf").expect("file");
    std::fs::remove_file(bin.join("python")).expect("rm");
    let ReleaseCheck::Checked(found) =
        check_release(&release, &manifest, me(), &token()).expect("checked")
    else {
        panic!("not checked");
    };
    assert_eq!(found.bad, [bin.join("python3")]);
    assert_eq!(found.missing, [bin.join("python")]);
    // The two regular files; neither changed link was read.
    assert_eq!(found.checked, 2);
}

/// A manifest entry naming a path above the release, or with a digest
/// that isn't one, is bad and never opened: a damaged manifest can't
/// make root read outside the release.
#[test]
fn a_manifest_entry_outside_the_release_or_with_a_broken_digest_is_bad() {
    let (dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    // The same bytes as the entry names: read, it would count as good.
    std::fs::write(dir.path().join("escape"), "elf").expect("escape");
    let mut stored: ReleaseManifest =
        serde_json::from_slice(&std::fs::read(&manifest).expect("read")).expect("parse");
    let digest = stored.files["cpython/bin/python3.12"].sha256.clone();
    stored.files.insert(
        "../../escape".to_owned(),
        FileEntry {
            sha256: digest,
            size: 3,
        },
    );
    stored
        .files
        .get_mut("cpython/lib/python3.12/smtplib.py")
        .expect("smtplib")
        .sha256 = "not hex".to_owned();
    stored
        .links
        .insert("../../escape-link".to_owned(), "python3.12".to_owned());
    std::fs::write(&manifest, serde_json::to_vec(&stored).expect("json")).expect("write");
    let ReleaseCheck::Checked(found) =
        check_release(&release, &manifest, me(), &token()).expect("checked")
    else {
        panic!("not checked");
    };
    assert_eq!(
        found.bad,
        [
            release.join("../../escape"),
            release.join("../../escape-link"),
            release.join("cpython/lib/python3.12/smtplib.py"),
        ]
    );
    // The untouched file and link only.
    assert_eq!(found.checked, 2);
    assert_eq!(found.missing, Vec::<PathBuf>::new());
}

/// A manifest whose directory is a file, or that is a directory
/// itself, is refused with its path, not read.
#[test]
fn a_manifest_that_isnt_a_file_in_a_directory_is_refused() {
    let (dir, release, _) = release();
    let file_dir = dir.path().join("manifests");
    std::fs::write(&file_dir, "not a directory").expect("file");
    let manifest = file_dir.join("python-3-12-15-x.json");
    match check_release(&release, &manifest, me(), &token()) {
        Ok(ReleaseCheck::Untrusted(why)) => assert_eq!(
            why,
            format!(
                "{}: {}",
                file_dir.display(),
                io::Error::from(rustix::io::Errno::NOTDIR)
            )
        ),
        other => panic!("used: {other:?}"),
    }
    std::fs::remove_file(&file_dir).expect("rm");
    // Both 0755 whatever the umask: a trusted directory, then a
    // directory where the manifest goes.
    for made in [&file_dir, &manifest] {
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o755)
            .create(made)
            .expect("a directory");
        std::fs::set_permissions(made, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    match check_release(&release, &manifest, me(), &token()) {
        Ok(ReleaseCheck::Untrusted(why)) => {
            assert_eq!(why, format!("{}: not a regular file", manifest.display()));
        }
        other => panic!("used: {other:?}"),
    }
}

/// A manifest that can't be written (its directory's place taken by a
/// file, or its own by a directory) is the write's error, naming the
/// manifest; no temporary file is left beside it.
#[test]
fn a_manifest_that_cant_be_written_names_it() {
    let (dir, release, _) = release();
    std::fs::write(dir.path().join("manifests"), "not a directory").expect("file");
    let manifest = dir.path().join("manifests/python-3-12-15-x.json");
    let named = |err: &WriteError| {
        assert!(
            matches!(err, WriteError::Write { path, .. } if *path == manifest),
            "{err:?}"
        );
        assert!(
            err.to_string().starts_with(&format!(
                "write Python release manifest {}: ",
                manifest.display()
            )),
            "{err}"
        );
    };
    named(&write_release_manifest(&release, &manifest, me()).expect_err("not written"));
    std::fs::remove_file(dir.path().join("manifests")).expect("rm");
    std::fs::create_dir_all(manifest.join("taken")).expect("in the way");
    named(&write_release_manifest(&release, &manifest, me()).expect_err("not renamed"));
    let left: Vec<_> = std::fs::read_dir(dir.path().join("manifests"))
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["python-3-12-15-x.json"]);
}

/// A release that isn't sb's (here: sb's owner taken as another uid,
/// as after a swap by `/srv/python`'s owner) gets no manifest.
#[test]
fn a_release_that_isnt_sbs_gets_no_manifest() {
    let (_dir, release, manifest) = release();
    let err = write_release_manifest(&release, &manifest, me() + 1).expect_err("refused");
    assert!(err.to_string().contains("owned by uid"), "{err}");
    assert!(!manifest.exists());
}

#[test]
fn a_release_without_a_manifest_is_not_checked() {
    let (_dir, release, manifest) = release();
    assert_eq!(
        check_release(&release, &manifest, me(), &token()),
        Ok(ReleaseCheck::NoManifest)
    );
    std::fs::create_dir_all(manifest.parent().expect("dir")).expect("dir");
    assert_eq!(
        check_release(&release, &manifest, me(), &token()),
        Ok(ReleaseCheck::NoManifest)
    );
}

/// A manifest someone else could have rewritten is never used: owned
/// by another user (here: sb's owner taken as another uid), writable
/// by group or others, in such a directory, or a link.
#[test]
fn an_untrusted_manifest_is_reported_not_used() {
    let (dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    let untrusted = |owner: u32| match check_release(&release, &manifest, owner, &token()) {
        Ok(ReleaseCheck::Untrusted(why)) => why,
        other => panic!("trusted: {other:?}"),
    };
    let other = me() + 1;
    assert!(
        untrusted(other).contains(&format!("not {other}")),
        "{}",
        untrusted(other)
    );
    let chmod = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    chmod(&manifest, 0o664);
    assert!(untrusted(me()).contains("writable by group or others (mode 664)"));
    chmod(&manifest, 0o644);
    let parent = manifest.parent().expect("dir");
    chmod(parent, 0o777);
    assert!(untrusted(me()).contains("writable by group or others (mode 777)"));
    chmod(parent, 0o755);
    let elsewhere = dir.path().join("elsewhere.json");
    std::fs::rename(&manifest, &elsewhere).expect("move");
    symlink(&elsewhere, &manifest).expect("link");
    assert!(untrusted(me()).contains(&manifest.display().to_string()));
}

/// A manifest of another schema is not used.
#[test]
fn a_manifest_of_another_schema_is_refused() {
    let (_dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    let text = std::fs::read_to_string(&manifest).expect("manifest");
    std::fs::write(&manifest, text.replace("\"schema\":1", "\"schema\":2")).expect("schema");
    match check_release(&release, &manifest, me(), &token()) {
        Ok(ReleaseCheck::Untrusted(why)) => assert!(why.contains("schema 2, not 1"), "{why}"),
        other => panic!("used: {other:?}"),
    }
}

/// As root (the gate runs the tests so): a manifest owned by another
/// user is refused for root.
#[test]
fn as_root_a_manifest_owned_by_nobody_is_refused() {
    if !sb_cli_core::testing::root_tests() {
        return;
    }
    let (_dir, release, manifest) = release();
    write_release_manifest(&release, &manifest, me()).expect("written");
    // nobody's uid on Ubuntu (base-passwd).
    let nobody = Some(rustix::fs::Uid::from_raw(65534));
    rustix::fs::chown(&manifest, nobody, None).expect("chown");
    assert_eq!(
        check_release(&release, &manifest, 0, &token()),
        Ok(ReleaseCheck::Untrusted(format!(
            "{} is owned by uid 65534, not 0",
            manifest.display()
        )))
    );
}

#[test]
fn hash_release_files_hashes_in_parallel_and_reports_hash_error() {
    let dir = tempfile::tempdir().expect("dir");
    let mut to_hash = Vec::new();
    for i in 0..8 {
        let rel = PathBuf::from(format!("f{i}.py"));
        let full = dir.path().join(&rel);
        std::fs::write(&full, format!("body-{i}")).expect("write");
        to_hash.push((full, rel, format!("f{i}.py")));
    }
    let root = open_root(dir.path()).expect("root");
    let hashed = hash_release_files(&root, &to_hash).expect("hashed");
    assert_eq!(hashed.len(), 8);
    for i in 0..8 {
        let entry = &hashed[&format!("f{i}.py")];
        assert_eq!(
            entry.size,
            u64::try_from(format!("body-{i}").len()).unwrap()
        );
    }
    let missing = dir.path().join("gone.py");
    let err = hash_release_files(
        &root,
        &[(missing.clone(), PathBuf::from("gone.py"), "gone.py".into())],
    )
    .expect_err("missing file fails");
    match err {
        WriteError::Hash { path, cause } => {
            assert_eq!(path, missing);
            assert_eq!(cause.kind(), io::ErrorKind::NotFound);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

/// Rows with a digest one byte too long or too short for a sha256 are
/// bad, beside one that is right.
#[test]
fn a_digest_of_another_length_is_bad() {
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    for length in [0, 31, 33, 34, 64] {
        assert_eq!(record_digest(&engine.encode(vec![7; length])), None);
    }
    assert_eq!(record_digest(&engine.encode([7; 32])), Some([7; 32]));
}

/// Three rows for one file, the first and the last agreeing: still
/// conflicting, and listed once.
#[test]
fn a_file_two_of_three_rows_agree_on_is_conflicting() {
    let (_dir, venv, site) = venv();
    let row = |bytes: &[u8]| format!("pkg/__init__.py,sha256={},10\n", digest(bytes));
    for (dist, bytes) in [("b-2.0", b"VALUE = 9\n"), ("z-2.0", b"VALUE = 1\n")] {
        let info = site.join(format!("{dist}.dist-info"));
        std::fs::create_dir(&info).expect("dist-info");
        std::fs::write(info.join("RECORD"), row(bytes)).expect("record");
    }
    let found = packages(&venv, &token()).expect("checked");
    assert_eq!(found.conflicting, [site.join("pkg/__init__.py")]);
    assert_eq!(found.checked, 2);
    assert!(!found.damaged());
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..proptest::prelude::ProptestConfig::default()
    })]

    /// Whatever a list names, in a top directory itself or in one below
    /// it, the path is the one `within` resolves, byte for byte: for an
    /// ordinary name, joined as it is, and for any other.
    #[test]
    fn a_listed_names_path_is_withins(
        parts in proptest::collection::vec(
            proptest::sample::select(vec![
                "", ".", "..", "...", "pkg", "a b,c.py", ".hidden", "e\u{301}", "\\", "-x",
            ]),
            0..7,
        ),
        top in proptest::sample::select(vec!["/srv/venv", "/srv//x/./venv/", "/srv/x/../venv", "/"]),
        below in proptest::sample::select(vec!["", "lib/python3.12/site-packages", "../other"]),
    ) {
        let (top, name) = (Path::new(top), parts.join("/"));
        let dir = if below.is_empty() { top.to_path_buf() } else { top.join(below) };
        let expected = within(top, &dir.join(&name))
            .map(|path| path.strip_prefix(top).expect("beneath").as_os_str().to_owned());
        let found = Beneath::new(top, &dir).relative(&name).map(PathBuf::into_os_string);
        proptest::prop_assert_eq!(found, expected);
    }
}
