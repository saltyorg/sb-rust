use super::*;

/// A tree with a staged venv `new` under `releases/`.
fn staged() -> (tempfile::TempDir, Layout, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    let venv = layout.ansible_releases.join("new/venv");
    std::fs::create_dir_all(&venv).expect("venv");
    (dir, layout, venv)
}

/// The names in the active path's directory but the active path, the
/// releases and `previous`: a temporary link left behind shows here.
fn strays(layout: &Layout) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&layout.ansible)
        .expect("ansible")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| !["venv", "releases", "previous"].contains(&name.as_str()))
        .collect();
    names.sort();
    names
}

/// The releases' entries, by name.
fn releases(layout: &Layout) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&layout.ansible_releases)
        .expect("releases")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn a_first_activation_makes_the_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    let venv = layout.ansible_releases.join("new/venv");
    // No `releases/` yet: made, 0755, with the active path's parent.
    activate_generation(&layout, &venv).expect("activated");
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), venv);
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&layout.ansible_releases)
            .expect("releases")
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o755);
    assert!(strays(&layout).is_empty(), "{:?}", strays(&layout));
}

#[test]
fn an_active_link_is_replaced() {
    let (_dir, layout, venv) = staged();
    let old = layout.ansible_releases.join("old/venv");
    std::fs::create_dir_all(&old).expect("old");
    std::os::unix::fs::symlink(&old, &layout.active_venv).expect("link");
    activate_generation(&layout, &venv).expect("activated");
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), venv);
    assert!(old.is_dir(), "the old generation stays for the cleanup");
    assert!(strays(&layout).is_empty(), "{:?}", strays(&layout));
}

/// sb-go's `TestActivateGenerationAdoptsLegacyVenv`: the directory
/// moves to `releases/legacy-<stamp>/venv`, its files with it.
#[test]
fn a_legacy_directory_is_adopted() {
    let (_dir, layout, venv) = staged();
    std::fs::create_dir_all(layout.active_venv.join("bin")).expect("legacy");
    std::fs::write(layout.active_venv.join("bin/ansible"), "legacy").expect("file");
    activate_generation(&layout, &venv).expect("activated");
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), venv);
    let names = releases(&layout);
    let legacy = names
        .iter()
        .find(|name| name.starts_with("legacy-"))
        .expect("legacy generation");
    let stamp = legacy.strip_prefix("legacy-").expect("stamp");
    assert_eq!(stamp.len(), "20260807T120000.000000000".len(), "{stamp}");
    let moved = layout
        .ansible_releases
        .join(legacy)
        .join("venv/bin/ansible");
    assert_eq!(std::fs::read_to_string(moved).expect("moved"), "legacy");
}

/// The switch fails: the legacy directory is back where it was, and no
/// temporary link stays.
#[test]
fn a_failed_switch_puts_the_legacy_directory_back() {
    let (_dir, layout, venv) = staged();
    std::fs::create_dir_all(&layout.active_venv).expect("legacy");
    std::fs::write(layout.active_venv.join("marker"), "legacy").expect("file");
    let err = activate_with(&layout, &venv, |temporary, _| {
        drop(temporary);
        Err(io::Error::other("injected"))
    })
    .expect_err("injected");
    assert_eq!(err.to_string(), "activate Ansible venv: injected");
    let meta = std::fs::symlink_metadata(&layout.active_venv).expect("active");
    assert!(meta.is_dir(), "the legacy directory is back");
    assert!(layout.active_venv.join("marker").exists());
    assert!(strays(&layout).is_empty(), "{:?}", strays(&layout));
}

/// A failed rename through tempfile removes its temporary link.
#[test]
fn a_failed_rename_leaves_no_temporary_link() {
    let (_dir, layout, venv) = staged();
    // A non-empty directory can't be renamed over.
    std::fs::create_dir_all(layout.active_venv.join("x")).expect("dir");
    let _err = switch(&layout.active_venv, &venv, |temporary, link| {
        temporary.persist(link).map_err(|err| err.error)
    })
    .expect_err("over a directory");
    assert!(strays(&layout).is_empty(), "{:?}", strays(&layout));
}

/// A file at the active path is replaced as a link is (python-env
/// spec, difference 17; sb-go refuses it).
#[test]
fn a_file_at_the_active_path_is_replaced() {
    let (_dir, layout, venv) = staged();
    std::fs::write(&layout.active_venv, "a file").expect("file");
    activate_generation(&layout, &venv).expect("replaced");
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), venv);
    assert!(strays(&layout).is_empty(), "{:?}", strays(&layout));
}

/// Any `lstat` failure but a missing path stops the switch.
#[test]
fn an_uninspectable_active_path_is_refused() {
    let missing = io::Error::from(io::ErrorKind::NotFound);
    assert_eq!(found(Err(missing)).expect("missing"), Found::Replaceable);
    let err = found(Err(io::Error::other("injected"))).expect_err("other");
    assert_eq!(
        err.to_string(),
        "inspect active venv before switch: injected"
    );
}

#[test]
fn activation_errors_are_sb_gos() {
    let (_dir, layout, venv) = staged();
    // `releases` is a file: it can't be made.
    std::fs::remove_dir_all(&layout.ansible_releases).expect("rm");
    std::fs::write(&layout.ansible_releases, "").expect("file");
    let err = activate_generation(&layout, &venv).expect_err("releases");
    assert!(
        err.to_string()
            .starts_with("create Ansible releases directory: "),
        "{err}"
    );
}

#[test]
fn a_direct_child_is_one_entry_down() {
    let root = Path::new("/srv/ansible/releases");
    assert!(direct_child(Path::new("/srv/ansible/releases/gen"), root));
    for not in [
        "/srv/ansible/releases",
        "/srv/ansible/releases/gen/venv",
        "/srv/ansible/other/gen",
        "/srv/ansible/releases/../gen",
        "/elsewhere",
    ] {
        assert!(!direct_child(Path::new(not), root), "{not}");
    }
}

/// `releases/` swapped for a link to another folder after it was
/// checked: the cleanup lists and empties the folder it checked, and
/// the link's target keeps every entry, a name like the removed
/// one's too.
#[test]
fn a_releases_swapped_after_its_check_is_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("releases");
    let checked = dir.path().join("checked");
    let elsewhere = dir.path().join("elsewhere");
    for (folder, name) in [(&root, "keep"), (&root, "old"), (&elsewhere, "old")] {
        std::fs::create_dir_all(folder.join(name)).expect("entry");
        std::fs::write(folder.join(name).join("file"), "x").expect("file");
    }
    std::fs::write(elsewhere.join("precious"), "x").expect("precious");
    remove_others_with(&root, &root.join("keep"), || {
        std::fs::rename(&root, &checked).expect("move away");
        std::os::unix::fs::symlink(&elsewhere, &root).expect("swap in a link");
    })
    .expect("cleaned");
    assert!(elsewhere.join("old/file").exists());
    assert!(elsewhere.join("precious").exists());
    assert!(checked.join("keep/file").exists());
    assert!(!checked.join("old").exists());
}

/// A `releases/` that is a link or a file is refused as not a
/// directory, its target untouched; one that can't be opened for
/// another reason (a name too long) is a listing error.
#[test]
fn a_releases_that_isnt_a_directory_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    std::fs::create_dir_all(target.join("old")).expect("old");
    let linked = dir.path().join("linked");
    std::os::unix::fs::symlink(&target, &linked).expect("link");
    let file = dir.path().join("file");
    std::fs::write(&file, "x").expect("file");
    for root in [&linked, &file] {
        let err = remove_others(root, &root.join("keep")).expect_err("refused");
        assert!(
            matches!(&err, CleanupError::NotDirectory(path) if path == root),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!("releases {} is not a directory", root.display())
        );
    }
    assert!(target.join("old").is_dir());
    let long = dir.path().join("x".repeat(300));
    let err = remove_others(&long, &long.join("keep")).expect_err("too long");
    assert!(
        matches!(&err, CleanupError::List { cause, .. } if cause.raw_os_error() == Some(Errno::NAMETOOLONG.raw_os_error())),
        "{err:?}"
    );
}

/// A link among the entries is removed itself; its target stays.
#[test]
fn a_link_entry_is_removed_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("releases");
    let target = dir.path().join("target");
    std::fs::create_dir_all(root.join("keep")).expect("keep");
    std::fs::create_dir_all(&target).expect("target");
    std::fs::write(target.join("file"), "x").expect("file");
    std::os::unix::fs::symlink(&target, root.join("link")).expect("link");
    remove_others(&root, &root.join("keep")).expect("cleaned");
    assert!(std::fs::symlink_metadata(root.join("link")).is_err());
    assert!(target.join("file").exists());
    assert!(root.join("keep").is_dir());
}

/// `remove_release` removes only a direct child of `releases/`, never
/// through a link there; a missing child is nothing to remove, a
/// missing `releases/` an error.
#[test]
fn a_release_is_removed_only_directly_under_a_real_releases() {
    let dir = tempfile::tempdir().expect("tempdir");
    let releases = dir.path().join("releases");
    let err = remove_release(&releases, &releases.join("gone")).expect_err("no releases/");
    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    std::fs::create_dir_all(releases.join("gen/venv")).expect("gen");
    let err = remove_release(&releases, &releases.join("gen/venv")).expect_err("deeper");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
    let err = remove_release(&releases, &dir.path().join("gen")).expect_err("elsewhere");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
    assert!(releases.join("gen/venv").is_dir());
    assert!(
        remove_release(&releases, &releases.join("gone")).is_ok(),
        "no child"
    );
    // Another failure of the removal is its error.
    let long = releases.join("x".repeat(300));
    let err = remove_release(&releases, &long).expect_err("too long");
    assert_eq!(
        err.raw_os_error(),
        Some(Errno::NAMETOOLONG.raw_os_error()),
        "{err}"
    );
    remove_release(&releases, &releases.join("gen")).expect("removed");
    assert!(!releases.join("gen").exists());
    let linked = dir.path().join("linked");
    std::os::unix::fs::symlink(&releases, &linked).expect("link");
    std::fs::create_dir_all(releases.join("kept")).expect("kept");
    let err = remove_release(&linked, &linked.join("kept")).expect_err("a link");
    assert_eq!(err.kind(), io::ErrorKind::NotADirectory, "{err}");
    assert!(releases.join("kept").is_dir());
}

/// A resolved generation is found under a `releases/` reached
/// through a linked parent; one deeper or elsewhere is not, nor one
/// under a `releases/` that can't be resolved.
#[test]
fn a_release_entry_is_found_through_a_linked_parent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let disk = dir.path().join("disk");
    std::fs::create_dir_all(disk.join("ansible/releases/gen")).expect("gen");
    std::os::unix::fs::symlink(&disk, dir.path().join("srv")).expect("link");
    let releases = dir.path().join("srv/ansible/releases");
    let resolved = std::fs::canonicalize(disk.join("ansible/releases/gen")).expect("resolved");
    assert_eq!(
        release_entry(&resolved, &releases),
        Some(releases.join("gen"))
    );
    assert_eq!(release_entry(&resolved.join("venv"), &releases), None);
    assert_eq!(
        release_entry(&std::fs::canonicalize(&disk).expect("disk"), &releases),
        None
    );
    assert_eq!(release_entry(&resolved, &dir.path().join("missing")), None);
    assert_eq!(release_entry(Path::new("/"), &releases), None);
}

/// A missing `/proc` fails a directory's removal, and nothing of it
/// goes; a file still goes by unlink(2) alone.
#[test]
fn a_missing_proc_fails_a_directorys_removal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let releases = dir.path().join("releases");
    std::fs::create_dir_all(releases.join("gen/venv")).expect("gen");
    std::fs::write(releases.join("file"), "x").expect("file");
    let fds = dir.path().join("no-proc");
    let held = open_directory(&releases).expect("opened");
    let err = remove_entry_through(&held, OsStr::new("gen"), &fds).expect_err("no /proc");
    assert_eq!(
        err.to_string(),
        format!(
            "{} is missing: /proc must be mounted to remove a directory",
            fds.display()
        )
    );
    assert!(releases.join("gen/venv").is_dir());
    remove_entry_through(&held, OsStr::new("file"), &fds).expect("a file");
    assert!(!releases.join("file").exists());
}

/// A loop of links among a releases' parents is named as such, not
/// as a releases that isn't a directory.
#[test]
fn a_link_loop_above_the_releases_has_its_own_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let looped = dir.path().join("loop");
    std::os::unix::fs::symlink(&looped, &looped).expect("loop");
    let releases = looped.join("releases");
    let err = open_directory(&releases).expect_err("a loop");
    assert_eq!(
        err.to_string(),
        format!("{}: a loop of links in its path", releases.display())
    );
    assert_eq!(err.kind(), io::Error::from(Errno::LOOP).kind());
}

/// `still_made` holds while the path names the directory made, and
/// fails once it is gone or another directory; a path that can't be
/// read is its error.
#[test]
fn a_made_directory_is_checked_by_its_device_and_inode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let releases = open_releases(&dir.path().join("releases")).expect("releases");
    let path = dir.path().join("releases/gen");
    let made = make_release(&releases, "gen").expect("made");
    still_made(&made, &path).expect("the same");
    std::fs::rename(&path, dir.path().join("moved")).expect("moved");
    let replaced = format!("{} was replaced during the build", path.display());
    let err = still_made(&made, &path).expect_err("gone");
    assert_eq!(err.to_string(), replaced);
    std::fs::create_dir(&path).expect("another");
    let err = still_made(&made, &path).expect_err("another");
    assert_eq!(err.to_string(), replaced);
    let long = dir.path().join("x".repeat(300));
    let err = still_made(&made, &long).expect_err("too long");
    assert_eq!(err.raw_os_error(), Some(Errno::NAMETOOLONG.raw_os_error()));
}

/// A `releases/` that is a link is refused at activation: nothing is
/// made through it, and a legacy directory isn't moved.
#[test]
fn a_linked_releases_is_refused_at_activation() {
    let (dir, layout, venv) = staged();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(&layout.ansible_releases, &elsewhere).expect("move");
    std::os::unix::fs::symlink(&elsewhere, &layout.ansible_releases).expect("link");
    std::fs::create_dir_all(&layout.active_venv).expect("legacy");
    let err = activate_generation(&layout, &venv).expect_err("a link");
    assert_eq!(
        err.to_string(),
        format!(
            "create Ansible releases directory: {} is not a directory",
            layout.ansible_releases.display()
        )
    );
    let mut names: Vec<_> = std::fs::read_dir(&elsewhere)
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["new"]);
    assert!(layout.active_venv.is_dir(), "the legacy directory stays");
}

/// sb-go's `TestRemoveObsoletePreviousLinkRejectsDirectory`.
#[test]
fn a_previous_directory_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("previous");
    std::fs::create_dir(&path).expect("dir");
    let err = remove_previous_link(&path).expect_err("a directory");
    assert_eq!(
        err.to_string(),
        format!(
            "obsolete previous venv path {} is not a symlink",
            path.display()
        )
    );
    assert!(path.is_dir());
    assert!(remove_previous_link(&dir.path().join("absent")).is_ok());
}

/// `release_entry` refuses a `releases/` that is itself a symlink, while
/// still accepting a symlinked ancestor (such as `/srv` on another disk).
#[test]
fn release_entry_refuses_a_symlinked_releases_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let real = dir.path().join("real");
    let gen_dir = real.join("gen-1");
    std::fs::create_dir_all(&gen_dir).expect("gen");
    let linked_releases = dir.path().join("releases");
    std::os::unix::fs::symlink(&real, &linked_releases).expect("link");
    let resolved = std::fs::canonicalize(&gen_dir).expect("canonical");
    assert_eq!(release_entry(&resolved, &linked_releases), None);
}

/// `open_directory` refuses a symlinked directory even with a trailing slash.
#[test]
fn open_directory_refuses_symlink_with_trailing_slash() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    std::fs::create_dir(&target).expect("target");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).expect("link");
    let with_slash = PathBuf::from(format!("{}/", link.display()));
    let err = open_directory(&with_slash).expect_err("refused");
    assert_eq!(err.kind(), io::ErrorKind::NotADirectory);
}
