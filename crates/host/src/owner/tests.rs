use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::symlink;

use super::*;

/// Ids no file in a fresh temp tree has.
const OTHER: Ids = Ids {
    uid: 1 << 30,
    gid: 1 << 30,
};

/// The ids `path` has now.
fn ids_of(path: &Path) -> Ids {
    let metadata = path.symlink_metadata().expect("lstat");
    Ids {
        uid: metadata.uid(),
        gid: metadata.gid(),
    }
}

/// An `lchown` that records each path and changes nothing.
fn recorder(seen: &RefCell<Vec<PathBuf>>) -> impl FnMut(&Path, Ids) -> io::Result<()> + '_ {
    |path, _| {
        seen.borrow_mut().push(path.to_path_buf());
        Ok(())
    }
}

/// A walk's change that records each entry's path and changes nothing.
fn tree_recorder(
    seen: &RefCell<Vec<PathBuf>>,
) -> impl FnMut(&Entry<'_>, Ids) -> io::Result<()> + '_ {
    |entry, _| {
        seen.borrow_mut().push(entry.path.clone());
        Ok(())
    }
}

/// The walk of `root` by one thread alone, nothing split off: the order
/// is the directory's, so a test can change the tree at a given entry.
/// In place of the whole [`super::ensure_tree`], whose threads have none.
fn ensure_tree(
    root: &Path,
    ids: Ids,
    chown: &mut impl FnMut(&Entry<'_>, Ids) -> io::Result<()>,
) -> Result<usize, OwnerError> {
    let crew = Crew::new(Walk::new(root, MAX_OPEN));
    worked(crew, root, ids, chown)
}

/// `crew`'s walk of `root` done by this thread: the count, or the failure
/// as [`super::ensure_tree`] gives it.
fn worked(
    crew: Crew,
    root: &Path,
    ids: Ids,
    chown: &mut impl FnMut(&Entry<'_>, Ids) -> io::Result<()>,
) -> Result<usize, OwnerError> {
    let changed = crew.work(root, ids, chown);
    crew.into_failure().map_or(Ok(changed), |cause| {
        Err(OwnerError::Recursive {
            root: root.to_path_buf(),
            cause: Box::new(cause),
        })
    })
}

#[test]
fn an_empty_user_skips_without_a_lookup() {
    let found = ids_with("", |_| panic!("looked up")).expect("skipped");
    assert_eq!(found, None);
}

#[test]
fn an_unknown_user_skips() {
    assert_eq!(
        ids_with("nobody-here", |_| Ok(None)).expect("skipped"),
        None
    );
}

#[test]
fn a_known_user_gives_its_ids() {
    let ids = Ids { uid: 7, gid: 8 };
    assert_eq!(
        ids_with("saltbox", |_| Ok(Some(ids))).expect("ids"),
        Some(ids)
    );
}

#[test]
fn a_failed_lookup_names_the_user() {
    let error = ids_with("seed", |_| Err(nix::errno::Errno::EIO)).expect_err("failed");
    assert_eq!(
        error.to_string(),
        "look up user seed: Input/output error (os error 5)"
    );
}

#[test]
fn the_system_lookup_finds_root_and_misses_an_unknown_user() {
    assert_eq!(
        lookup("root").expect("lookup"),
        Some(Ids { uid: 0, gid: 0 })
    );
    assert_eq!(
        lookup("sb-rust-user-that-does-not-exist-7fcd24d1").expect("lookup"),
        None
    );
}

#[test]
fn the_public_calls_skip_an_unknown_user() {
    let dir = tempfile::tempdir().expect("tempdir");
    let unknown = "sb-rust-user-that-does-not-exist-7fcd24d1";
    ensure_owner(unknown, &[dir.path()]).expect("skipped");
    ensure_owner_recursive(unknown, &[dir.path()]).expect("skipped");
    ensure_owner("", &[dir.path()]).expect("skipped");
    ensure_owner_recursive("", &[dir.path()]).expect("skipped");
}

#[test]
fn the_public_calls_keep_the_current_owner() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("file"), "x").expect("file");
    // The test's own user, by its passwd entry, on purpose: the name
    // sb would be given; a user with none fails here, saying so.
    let me = User::from_uid(nix::unistd::geteuid())
        .expect("lookup")
        .expect("current user");
    let before = ids_of(&dir.path().join("file"));
    ensure_owner(&me.name, &[dir.path()]).expect("owner");
    ensure_owner_recursive(&me.name, &[dir.path()]).expect("recursive");
    assert_eq!(ids_of(&dir.path().join("file")), before);
}

#[test]
fn the_system_lchown_reports_a_missing_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = lchown(&dir.path().join("missing"), OTHER).expect_err("missing");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_path_with_other_ids_is_changed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = RefCell::new(Vec::new());
    let changed = ensure_path(dir.path(), OTHER, &mut recorder(&seen)).expect("owner");
    assert!(changed);
    assert_eq!(*seen.borrow(), [dir.path().to_path_buf()]);
}

#[test]
fn a_path_with_the_same_ids_is_left() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = RefCell::new(Vec::new());
    let ids = ids_of(dir.path());
    let changed = ensure_path(dir.path(), ids, &mut recorder(&seen)).expect("owner");
    assert!(!changed);
    assert!(seen.borrow().is_empty());
}

#[test]
fn a_path_differing_only_in_uid_or_gid_is_changed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ids = ids_of(dir.path());
    for differing in [
        Ids {
            uid: OTHER.uid,
            ..ids
        },
        Ids {
            gid: OTHER.gid,
            ..ids
        },
    ] {
        let seen = RefCell::new(Vec::new());
        assert!(ensure_path(dir.path(), differing, &mut recorder(&seen)).expect("owner"));
        assert_eq!(seen.borrow().len(), 1);
    }
}

#[test]
fn a_missing_path_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = RefCell::new(Vec::new());
    let missing = dir.path().join("missing");
    assert!(!ensure_path(&missing, OTHER, &mut recorder(&seen)).expect("skipped"));
    assert!(seen.borrow().is_empty());
}

#[test]
fn a_symlink_is_changed_itself_not_its_target() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    fs::write(&target, "x").expect("target");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("link");
    let seen = RefCell::new(Vec::new());
    ensure_path(&link, OTHER, &mut recorder(&seen)).expect("owner");
    assert_eq!(*seen.borrow(), [link]);
}

#[test]
fn a_dangling_symlink_is_changed_not_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let link = dir.path().join("link");
    symlink(dir.path().join("gone"), &link).expect("link");
    let seen = RefCell::new(Vec::new());
    assert!(ensure_path(&link, OTHER, &mut recorder(&seen)).expect("owner"));
}

#[test]
fn an_uninspectable_path_names_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("file");
    fs::write(&file, "x").expect("file");
    let below = file.join("below");
    let seen = RefCell::new(Vec::new());
    let error = ensure_path(&below, OTHER, &mut recorder(&seen)).expect_err("failed");
    assert_eq!(
        error.to_string(),
        format!(
            "inspect ownership of {}: Not a directory (os error 20)",
            below.display()
        )
    );
}

#[test]
fn a_failed_lchown_names_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = ensure_path(dir.path(), OTHER, &mut |_, _| {
        Err(io::Error::from_raw_os_error(1))
    })
    .expect_err("failed");
    assert_eq!(
        error.to_string(),
        format!(
            "set ownership of {}: Operation not permitted (os error 1)",
            dir.path().display()
        )
    );
}

#[test]
fn a_tree_is_changed_entry_by_entry_and_counted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir(root.join("sub")).expect("sub");
    fs::write(root.join("sub/file"), "x").expect("file");
    fs::write(root.join("top"), "x").expect("top");
    let seen = RefCell::new(Vec::new());
    let changed = ensure_tree(root, OTHER, &mut tree_recorder(&seen)).expect("tree");
    assert_eq!(changed, 4);
    let mut seen = seen.into_inner();
    seen.sort();
    assert_eq!(
        seen,
        [
            root.to_path_buf(),
            root.join("sub"),
            root.join("sub/file"),
            root.join("top")
        ]
    );
}

#[test]
fn a_tree_with_the_same_ids_changes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("file"), "x").expect("file");
    let seen = RefCell::new(Vec::new());
    let ids = ids_of(dir.path());
    let changed = ensure_tree(dir.path(), ids, &mut tree_recorder(&seen)).expect("tree");
    assert_eq!(changed, 0);
    assert!(seen.borrow().is_empty());
}

#[test]
fn a_tree_entry_differing_only_in_uid_or_gid_is_changed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ids = ids_of(dir.path());
    for differing in [
        Ids {
            uid: OTHER.uid,
            ..ids
        },
        Ids {
            gid: OTHER.gid,
            ..ids
        },
    ] {
        let seen = RefCell::new(Vec::new());
        assert_eq!(
            ensure_tree(dir.path(), differing, &mut tree_recorder(&seen)).expect("tree"),
            1
        );
    }
}

#[test]
fn a_tree_changes_a_symlink_not_its_target() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().join("target");
    fs::create_dir(&target).expect("target");
    fs::write(target.join("inner"), "x").expect("inner");
    let link = root.path().join("active");
    symlink(&target, &link).expect("link");
    let seen = RefCell::new(Vec::new());
    ensure_tree(root.path(), OTHER, &mut tree_recorder(&seen)).expect("tree");
    let seen = seen.into_inner();
    assert!(seen.contains(&root.path().to_path_buf()), "{seen:?}");
    assert!(seen.contains(&link), "{seen:?}");
    assert!(
        !seen.iter().any(|path| path.starts_with(outside.path())),
        "{seen:?}"
    );
}

#[test]
fn a_symlinked_root_changes_only_the_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    fs::create_dir(&target).expect("target");
    fs::write(target.join("inner"), "x").expect("inner");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("link");
    let seen = RefCell::new(Vec::new());
    assert_eq!(
        ensure_tree(&link, OTHER, &mut tree_recorder(&seen)).expect("tree"),
        1
    );
    assert_eq!(*seen.borrow(), [link]);
}

#[test]
fn a_missing_root_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = RefCell::new(Vec::new());
    let missing = dir.path().join("missing");
    assert_eq!(
        ensure_tree(&missing, OTHER, &mut tree_recorder(&seen)).expect("skipped"),
        0
    );
    assert!(seen.borrow().is_empty());
}

#[test]
fn a_directory_that_vanishes_mid_walk_is_skipped_and_the_walk_goes_on() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for sub in ["a", "b"] {
        fs::create_dir(root.join(sub)).expect("sub");
        fs::write(root.join(sub).join("file"), "x").expect("file");
    }
    let gone = root.join("a");
    let mut seen = Vec::new();
    // Removing `a` when it's changed, before Walk opens it: its
    // listing fails with ENOENT.
    let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        let path = entry.path.as_path();
        if path == gone {
            fs::remove_dir_all(path).expect("remove");
        }
        seen.push(path.to_path_buf());
        Ok(())
    })
    .expect("tree");
    seen.sort();
    assert_eq!(
        seen,
        [
            root.to_path_buf(),
            root.join("a"),
            root.join("b"),
            root.join("b/file")
        ]
    );
    assert_eq!(changed, 4);
}

#[test]
fn an_entry_that_vanishes_before_lchown_is_skipped_uncounted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(root.join("gone"), "x").expect("gone");
    fs::write(root.join("kept"), "x").expect("kept");
    let mut seen = Vec::new();
    let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        let path = entry.path.as_path();
        if path.ends_with("gone") {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        seen.push(path.to_path_buf());
        Ok(())
    })
    .expect("tree");
    assert_eq!(changed, 2);
    seen.sort();
    assert_eq!(seen, [root.to_path_buf(), root.join("kept")]);
}

#[test]
fn a_file_that_vanishes_before_its_lstat_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for name in ["one", "two"] {
        fs::write(root.join(name), "x").expect("file");
    }
    // The directory is listed in one read (two names), so whichever
    // file comes first removes the other after the listing, and the
    // other's lstat finds nothing. UNVERIFIED that every filesystem
    // lists both names in one getdents call; tmpfs and ext4 do.
    let mut seen = Vec::new();
    let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        let path = entry.path.as_path();
        if path != root {
            for name in ["one", "two"] {
                let other = root.join(name);
                if other != path {
                    fs::remove_file(other).ok();
                }
            }
        }
        seen.push(path.to_path_buf());
        Ok(())
    })
    .expect("tree");
    assert_eq!(changed, 2, "{seen:?}");
}

#[test]
fn an_uninspectable_root_nests_the_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("file");
    fs::write(&file, "x").expect("file");
    let below = file.join("below");
    let seen = RefCell::new(Vec::new());
    let error = ensure_tree(&below, OTHER, &mut tree_recorder(&seen)).expect_err("failed");
    assert_eq!(
        error.to_string(),
        format!(
            "set recursive ownership of {0}: inspect ownership of {0}: Not a directory (os error 20)",
            below.display()
        )
    );
}

#[test]
fn a_failed_lchown_in_a_tree_nests_the_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(root.join("file"), "x").expect("file");
    let file = root.join("file");
    let error = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        let path = entry.path.as_path();
        if path == file {
            Err(io::Error::from_raw_os_error(1))
        } else {
            Ok(())
        }
    })
    .expect_err("failed");
    assert_eq!(
        error.to_string(),
        format!(
            "set recursive ownership of {}: set ownership of {}: Operation not permitted (os error 1)",
            root.display(),
            file.display()
        )
    );
}

/// What a walk gave: each entry's path under the root and its type
/// (`d`, `f`, `l`: not following a link), or an error's text
/// (`inspect ownership of <path>: <cause>`), the root's path in both
/// as `ROOT`.
type Walked = Vec<Result<(String, char), String>>;

/// `path`'s record in [`Walked`], under `root`: a link, a directory
/// or a file (walkdir 3 gives its own `Metadata`, rustix gives `FileType`).
fn record(root: &Path, path: &Path, link: bool, dir: bool) -> (String, char) {
    let kind = if link {
        'l'
    } else if dir {
        'd'
    } else {
        'f'
    };
    let under = path.strip_prefix(root).expect("under the root");
    (format!("ROOT/{}", under.display()), kind)
}

/// `text` with `root`'s path as `ROOT`.
fn rooted(root: &Path, text: &str) -> String {
    text.replace(&root.display().to_string(), "ROOT")
}

/// walkdir's walk as `ensure_tree` used it (2.5) until 2026-11-20
/// (`follow_links(false)`, `follow_root_links(false)`, then each
/// entry's `metadata`), its errors as walkdir's text, `after` called
/// with each entry given. walkdir 3.1.1 gives the trees here what
/// 2.5 gave: the same entries, order and errors.
fn walkdir_reference(root: &Path, mut after: impl FnMut(&Path)) -> Walked {
    let mut walked = Vec::new();
    let walk = walkdir::WalkDir::new(root)
        .follow_links(false)
        .follow_root_links(false);
    for entry in walk {
        match entry.and_then(|entry| entry.metadata().map(|meta| (entry, meta))) {
            Ok((entry, metadata)) => {
                let (link, dir) = (metadata.is_symlink(), metadata.is_dir());
                walked.push(Ok(record(root, entry.path(), link, dir)));
                after(entry.path());
            }
            Err(error) => {
                let path = error.path().map_or_default(Path::to_path_buf);
                let cause = error.into_io_error().expect("an I/O error");
                let text = format!("inspect ownership of {}: {cause}", path.display());
                walked.push(Err(rooted(root, &text)));
            }
        }
    }
    walked
}

/// [`Walk`] over `root`, as [`walkdir_reference`] records it.
fn walked(root: &Path, max_open: usize, mut after: impl FnMut(&Path)) -> Walked {
    let mut walked = Vec::new();
    let mut walk = Walk::new(root, max_open);
    while let Some(found) = walk.next() {
        match found {
            Ok(found) => {
                let path = walk.path(&found);
                let kind = FileType::from_raw_mode(found.stat.st_mode);
                walked.push(Ok(record(
                    root,
                    &path,
                    kind == FileType::Symlink,
                    kind == FileType::Directory,
                )));
                after(&path);
            }
            Err(error) => walked.push(Err(rooted(root, &error.to_string()))),
        }
    }
    walked
}

/// How many directories a chain under the tree goes down: more than
/// [`MAX_OPEN`].
const DEEP: usize = MAX_OPEN + 8;

/// The entries [`varied_tree`] makes, the root's included: seven at
/// the top, four under `a`, the chain's directories and its file.
const TREE_ENTRIES: usize = 1 + 7 + 4 + DEEP + 1;

/// A tree with a bit of everything under `root`: nested directories,
/// files, an empty directory, symlinks to a directory, to a file and
/// to nothing, and a chain [`DEEP`] directories deep.
fn varied_tree(root: &Path) {
    fs::create_dir_all(root.join("a/sub")).expect("a/sub");
    for file in ["a/1", "a/2", "a/sub/x", "b"] {
        fs::write(root.join(file), "x").expect("file");
    }
    fs::create_dir(root.join("empty")).expect("empty");
    symlink(root.join("a"), root.join("link-dir")).expect("link-dir");
    symlink(root.join("b"), root.join("link-file")).expect("link-file");
    symlink(root.join("missing"), root.join("dangling")).expect("dangling");
    let mut deep = root.join("deep");
    for level in 0..DEEP {
        deep.push(format!("d{level}"));
    }
    fs::create_dir_all(&deep).expect("deep");
    fs::write(deep.join("bottom"), "x").expect("bottom");
}

#[test]
fn the_walk_gives_what_walkdir_gave_in_its_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    fs::create_dir(&root).expect("root");
    varied_tree(&root);
    let reference = walkdir_reference(&root, |_| {});
    assert_eq!(reference.len(), TREE_ENTRIES, "{reference:#?}");
    assert!(reference.iter().all(Result::is_ok), "{reference:#?}");
    for max_open in [0, 1, 2, MAX_OPEN] {
        assert_eq!(
            walked(&root, max_open, |_| {}),
            reference,
            "max_open {max_open}"
        );
    }
}

#[test]
fn the_walk_gives_what_walkdir_gave_for_odd_roots() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    fs::create_dir(&target).expect("target");
    fs::write(target.join("inner"), "x").expect("inner");
    let file = dir.path().join("file");
    fs::write(&file, "x").expect("file");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("link");
    for root in [
        link,
        file.clone(),
        dir.path().join("missing"),
        file.join("below"),
    ] {
        assert_eq!(
            walked(&root, MAX_OPEN, |_| {}),
            walkdir_reference(&root, |_| {}),
            "{}",
            root.display()
        );
    }
}

#[test]
fn the_walk_keeps_at_most_max_open_listings_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    varied_tree(dir.path());
    for max_open in [1, 2, 3] {
        let mut walk = Walk::new(dir.path(), max_open);
        let mut given = 0;
        while let Some(found) = walk.next() {
            found.expect("found");
            given += 1;
            let open = walk
                .stack
                .iter()
                .filter(|listing| listing.dir().is_some())
                .count();
            assert!(open <= max_open, "{open} open of at most {max_open}");
        }
        assert_eq!(given, TREE_ENTRIES);
    }
}

/// Two directories in a fresh `root`, in the order the directory
/// lists them.
fn two_directories(root: &Path) -> [PathBuf; 2] {
    for name in ["p", "q"] {
        fs::create_dir(root.join(name)).expect("dir");
    }
    let listed: Vec<PathBuf> = fs::read_dir(root)
        .expect("list")
        .map(|entry| entry.expect("entry").path())
        .collect();
    listed.try_into().expect("two entries")
}

/// The `after` that makes `later`, listed as a directory, a file
/// once `earlier` is given: its open then fails, `Not a directory`.
fn replace_after(earlier: PathBuf, later: PathBuf) -> impl FnMut(&Path) {
    move |given| {
        if given == earlier {
            fs::remove_dir(&later).expect("remove");
            fs::write(&later, "x").expect("file");
        }
    }
}

#[test]
fn a_directory_that_cannot_be_opened_fails_as_walkdirs_did() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (ours, theirs) = (dir.path().join("ours"), dir.path().join("theirs"));
    let mut runs = Vec::new();
    for root in [&ours, &theirs] {
        fs::create_dir(root).expect("root");
        runs.push(two_directories(root));
    }
    let [first, second] = runs[0].clone();
    let walked = walked(&ours, MAX_OPEN, replace_after(first, second.clone()));
    let [first, second] = runs[1].clone();
    let reference = walkdir_reference(&theirs, replace_after(first, second.clone()));
    assert_eq!(walked, reference);
    let name = second.file_name().expect("name").to_string_lossy();
    assert_eq!(
        walked.last(),
        Some(&Err(format!(
            "inspect ownership of ROOT/{name}: Not a directory (os error 20)"
        )))
    );
}

/// `dir` moved out of the tree to `moved`, a link to `outside` put in
/// its place: the swap a walk must not follow.
fn swap_for_link(dir: &Path, moved: &Path, outside: &Path) {
    fs::rename(dir, moved).expect("move");
    symlink(outside, dir).expect("link");
}

#[test]
fn a_directory_swapped_for_a_link_once_given_is_not_listed_through_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let sub = root.join("sub");
    fs::create_dir_all(sub.join("deeper")).expect("sub/deeper");
    fs::write(sub.join("deeper/mine"), "x").expect("mine");
    let outside = dir.path().join("outside");
    fs::create_dir_all(outside.join("deeper")).expect("outside/deeper");
    fs::write(outside.join("deeper/theirs"), "x").expect("theirs");
    let moved = dir.path().join("moved");
    let walked = walked(&root, MAX_OPEN, |given| {
        if given == sub {
            swap_for_link(&sub, &moved, &outside);
        }
    });
    assert!(
        !walked
            .iter()
            .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
        "{walked:#?}"
    );
    assert!(
        matches!(walked.last(), Some(Err(text)) if text.starts_with("inspect ownership of ROOT/sub: ")),
        "{walked:#?}"
    );
}

#[test]
fn a_closed_listing_is_not_opened_again_through_a_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let a = root.join("a");
    let outside = dir.path().join("outside");
    for name in ["d0", "d1"] {
        fs::create_dir_all(a.join(name)).expect("a/d");
        fs::write(a.join(name).join("mine"), "x").expect("mine");
        fs::create_dir_all(outside.join(name)).expect("outside/d");
        fs::write(outside.join(name).join("theirs"), "x").expect("theirs");
    }
    let moved = dir.path().join("moved");
    let mut swapped = false;
    // One listing open: `a`'s is closed while its first directory is
    // walked, its other one still to give, and opened again after.
    let walked = walked(&root, 1, |given| {
        if !swapped && given.ends_with("mine") {
            swap_for_link(&a, &moved, &outside);
            swapped = true;
        }
    });
    assert!(swapped);
    assert!(
        !walked
            .iter()
            .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
        "{walked:#?}"
    );
    let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
    assert_eq!(
        errors,
        [&Err(
            "inspect ownership of ROOT/a: Not a directory (os error 20)".to_owned()
        )],
        "{walked:#?}"
    );
}

#[test]
fn a_directory_removed_while_it_is_listed_ends_its_listing_and_the_walk_goes_on() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let a = root.join("a");
    fs::create_dir(&a).expect("a");
    for name in ["1", "2"] {
        fs::write(a.join(name), "x").expect("file");
    }
    fs::create_dir(root.join("b")).expect("b");
    fs::write(root.join("b/file"), "x").expect("b/file");
    let mut seen = Vec::new();
    ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        if entry.path.parent() == Some(a.as_path()) && a.exists() {
            fs::remove_dir_all(&a).expect("remove");
        }
        seen.push(entry.path.clone());
        Ok(())
    })
    .expect("tree");
    assert!(seen.contains(&root.join("b/file")), "{seen:?}");
}

/// A tree whose `sub` holds the files `one` and `two`, and a directory
/// `outside` beside it holding files of the same names: `(root, sub,
/// outside)`.
fn tree_and_outside(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let root = dir.join("root");
    let sub = root.join("sub");
    let outside = dir.join("outside");
    for at in [&sub, &outside] {
        fs::create_dir_all(at).expect("dir");
        for name in ["one", "two"] {
            fs::write(at.join(name), "x").expect("file");
        }
    }
    (root, sub, outside)
}

#[test]
fn a_directory_swapped_for_a_link_mid_listing_keeps_the_links_target_owned() {
    if !sb_cli_core::testing::root_tests() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, sub, outside) = tree_and_outside(dir.path());
    let moved = dir.path().join("moved");
    let before = ["one", "two"].map(|name| ids_of(&outside.join(name)));
    let mut swapped = false;
    ensure_tree(&root, OTHER, &mut |entry: &Entry<'_>, ids| {
        chown(entry, ids)?;
        let path = entry.path.as_path();
        if !swapped && path.parent() == Some(sub.as_path()) {
            swap_for_link(&sub, &moved, &outside);
            swapped = true;
        }
        Ok(())
    })
    .expect("tree");
    assert!(swapped);
    assert_eq!(
        ["one", "two"].map(|name| ids_of(&outside.join(name))),
        before
    );
    assert_eq!(
        ["one", "two"].map(|name| ids_of(&moved.join(name))),
        [OTHER; 2]
    );
}

#[test]
fn a_link_to_a_directory_outside_the_tree_keeps_its_target_owned() {
    if !sb_cli_core::testing::root_tests() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, _, outside) = tree_and_outside(dir.path());
    let link = root.join("link");
    symlink(&outside, &link).expect("link");
    let before = [&outside, &outside.join("one"), &outside.join("two")].map(|at| ids_of(at));
    ensure_tree(&root, OTHER, &mut chown).expect("tree");
    assert_eq!(
        [&outside, &outside.join("one"), &outside.join("two")].map(|at| ids_of(at)),
        before
    );
    assert_eq!(ids_of(&link), OTHER);
    assert_eq!(ids_of(&root.join("sub/one")), OTHER);
}

/// What the tree skips: a vanished entry anywhere; a link, a
/// non-directory or a directory moved out of the tree below the root
/// only; no other error.
#[test]
fn gone_is_a_vanished_entry_or_a_swap_below_the_root() {
    let root = Path::new("/r");
    let below = Path::new("/r/d");
    let errno = |errno: rustix::io::Errno| io::Error::from_raw_os_error(errno.raw_os_error());
    assert!(gone(root, root, &errno(rustix::io::Errno::NOENT)));
    assert!(gone(below, root, &errno(rustix::io::Errno::NOENT)));
    for swapped in [
        rustix::io::Errno::LOOP,
        rustix::io::Errno::NOTDIR,
        rustix::io::Errno::XDEV,
    ] {
        assert!(gone(below, root, &errno(swapped)));
        assert!(!gone(root, root, &errno(swapped)));
    }
    for other in [rustix::io::Errno::ACCESS, rustix::io::Errno::IO] {
        assert!(!gone(below, root, &errno(other)));
    }
    assert!(!gone(below, root, &io::Error::other("no errno")));
}

#[test]
fn a_directory_swapped_for_a_file_before_its_listing_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let [first, second] = two_directories(root);
    fs::write(first.join("inner"), "x").expect("inner");
    let mut replace = replace_after(first.clone(), second.clone());
    let mut seen = Vec::new();
    let changed = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        let path = entry.path.as_path();
        replace(path);
        seen.push(path.to_path_buf());
        Ok(())
    })
    .expect("skipped");
    assert_eq!(seen.len(), changed);
    assert!(seen.contains(&second), "{seen:?}");
    assert!(seen.contains(&first.join("inner")), "{seen:?}");
}

#[test]
fn a_directory_swapped_for_a_link_before_its_listing_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, sub, outside) = tree_and_outside(dir.path());
    fs::write(root.join("after"), "x").expect("after");
    let moved = dir.path().join("moved");
    let mut seen = Vec::new();
    ensure_tree(&root, OTHER, &mut |entry: &Entry<'_>, _| {
        if entry.path == sub {
            swap_for_link(&sub, &moved, &outside);
        }
        seen.push(entry.path.clone());
        Ok(())
    })
    .expect("skipped");
    assert!(seen.contains(&root.join("after")), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|path| path.starts_with(&sub) && *path != sub),
        "{seen:?}"
    );
}

#[test]
fn a_closed_listing_is_not_opened_again_through_a_link_above_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let a = root.join("a");
    let outside = dir.path().join("outside");
    for name in ["d0", "d1"] {
        fs::create_dir_all(a.join("b").join(name)).expect("a/b/d");
        fs::write(a.join("b").join(name).join("mine"), "x").expect("mine");
        fs::create_dir_all(outside.join("b").join(name)).expect("outside/b/d");
        fs::write(outside.join("b").join(name).join("theirs"), "x").expect("theirs");
    }
    let moved = dir.path().join("moved");
    let mut swapped = false;
    // One listing open: `a/b`'s is closed while its first directory
    // is walked, and opened again by its path from the root after `a`,
    // a name above it, became a link to a tree of the same shape.
    let walked = walked(&root, 1, |given| {
        if !swapped && given.ends_with("mine") {
            swap_for_link(&a, &moved, &outside);
            swapped = true;
        }
    });
    assert!(swapped);
    assert!(
        !walked
            .iter()
            .any(|entry| matches!(entry, Ok((path, _)) if path.ends_with("theirs"))),
        "{walked:#?}"
    );
    let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
    assert_eq!(
        errors,
        [&Err(
            "inspect ownership of ROOT/a/b: Too many levels of symbolic links (os error 40)"
                .to_owned()
        )],
        "{walked:#?}"
    );
}

#[test]
fn a_closed_listing_that_vanished_is_one_error_with_its_own_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let a = root.join("a");
    for name in ["d0", "d1", "d2", "d3"] {
        fs::create_dir_all(a.join(name)).expect("a/d");
        fs::write(a.join(name).join("mine"), "x").expect("mine");
    }
    let mut removed = false;
    let walked = walked(&root, 1, |given| {
        if !removed && given.ends_with("mine") {
            fs::remove_dir_all(&a).expect("remove");
            removed = true;
        }
    });
    assert!(removed);
    let errors: Vec<_> = walked.iter().filter(|entry| entry.is_err()).collect();
    assert_eq!(
        errors,
        [&Err(
            "inspect ownership of ROOT/a: No such file or directory (os error 2)".to_owned()
        )],
        "{walked:#?}"
    );
}

/// A root symlink passed with a trailing slash is still treated as a
/// symlink, never dereferenced into its target directory.
#[test]
fn a_root_symlink_with_trailing_slash_is_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target");
    fs::create_dir(&target).expect("target");
    fs::write(target.join("inside"), "x").expect("inside");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("link");
    let with_slash = PathBuf::from(format!("{}/", link.display()));
    let mut walk = Walk::new(&with_slash, MAX_OPEN);
    let first = walk.next().expect("root").expect("ok");
    assert_eq!(
        FileType::from_raw_mode(first.stat.st_mode),
        FileType::Symlink
    );
    assert!(walk.next().is_none(), "must not descend into target");
}

/// A crew for `root`'s walk in which `idle` threads seem to wait, so this
/// thread's walk splits off each directory it reaches until that many
/// parts wait, then walks them itself: what several threads do, in a
/// fixed order.
fn splitting(root: &Path, idle: usize, max_open: usize) -> Crew {
    let crew = Crew::new(Walk::new(root, max_open));
    let mut state = crew.lock();
    state.idle = idle;
    crew.wanted.store(state.wants(), Ordering::Relaxed);
    drop(state);
    crew
}

/// The device and inode of `entry` as the walk would change it: through
/// its directory's descriptor, whatever its path names now.
fn inode(entry: &Entry<'_>) -> (u64, u64) {
    let stat = match entry.at {
        At::Path => rustix::fs::lstat(&entry.path),
        At::Root(dir) => rustix::fs::fstat(dir),
        At::Name(dir, name) => rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW),
    }
    .expect("stat");
    (stat.st_dev, stat.st_ino)
}

/// The device and inode `path` names now.
fn inode_of(path: &Path) -> (u64, u64) {
    let metadata = path.symlink_metadata().expect("lstat");
    (metadata.dev(), metadata.ino())
}

/// One thread's walk, the splits and four threads change the same
/// entries of [`varied_tree`], each once, and count them.
#[test]
fn a_shared_walk_changes_what_one_threads_does() {
    let dir = tempfile::tempdir().expect("tempdir");
    varied_tree(dir.path());
    same_however_shared(dir.path(), TREE_ENTRIES);
}

/// `root`'s `entries` entries are each changed once and counted, by one
/// thread alone, by one that splits its walk for 1 to 3 others (with few
/// listings open too), and by four threads.
fn same_however_shared(root: &Path, entries: usize) {
    let mut alone: Vec<PathBuf> = Vec::new();
    let count = ensure_tree(root, OTHER, &mut |entry: &Entry<'_>, _| {
        alone.push(entry.path.clone());
        Ok(())
    });
    assert_eq!(count.expect("alone"), entries);
    alone.sort();
    assert_eq!(alone.len(), entries);
    for (idle, max_open) in [(1, 1), (1, MAX_OPEN), (3, 1), (3, MAX_OPEN / THREADS)] {
        let mut split = Vec::new();
        let count = worked(
            splitting(root, idle, max_open),
            root,
            OTHER,
            &mut |entry: &Entry<'_>, _| {
                assert_eq!(inode(entry), inode_of(&entry.path));
                split.push(entry.path.clone());
                Ok(())
            },
        );
        assert_eq!(count.expect("split"), entries);
        split.sort();
        assert_eq!(split, alone, "{idle} idle, max_open {max_open}");
    }
    let shared = Mutex::new(Vec::new());
    let count = super::ensure_tree(root, OTHER, &|entry: &Entry<'_>, _| {
        shared.lock().expect("lock").push(entry.path.clone());
        Ok(())
    });
    assert_eq!(count.expect("shared"), entries);
    let mut shared = shared.into_inner().expect("lock");
    shared.sort();
    assert_eq!(shared, alone);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        // Each case makes a tree on disk and walks it six times.
        cases: 32,
        failure_persistence: None,
        ..proptest::prelude::ProptestConfig::default()
    })]

    /// Whatever the tree's shape. Each number adds one entry: to the
    /// directory made so far it names (modulo their count), a directory, a
    /// file or a link to the tree's root by its remainder.
    #[test]
    fn any_tree_is_changed_the_same_however_it_is_shared(
        entries in proptest::collection::vec(0_usize..3_000, 0..60),
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        fs::create_dir(&root).expect("root");
        let mut dirs = vec![root.clone()];
        for (n, entry) in entries.iter().enumerate() {
            let path = dirs[entry / 3 % dirs.len()].join(n.to_string());
            match entry % 3 {
                0 => fs::write(&path, "x").expect("file"),
                1 => symlink(&root, &path).expect("link"),
                _ => {
                    fs::create_dir(&path).expect("dir");
                    dirs.push(path);
                }
            }
        }
        same_however_shared(&root, entries.len() + 1);
    }
}

/// No more parts ever wait than threads wait for one, so the listings
/// open stay within the walks' own limits.
#[test]
fn no_more_parts_wait_than_idle_threads() {
    let dir = tempfile::tempdir().expect("tempdir");
    varied_tree(dir.path());
    for idle in 0..THREADS {
        let crew = splitting(dir.path(), idle, 1);
        let mut most = 0;
        crew.work(dir.path(), OTHER, &mut |_: &Entry<'_>, _| {
            most = most.max(crew.lock().parts.len());
            Ok(())
        });
        assert!(most <= idle, "{most} parts for {idle} idle threads");
        assert_eq!(most > 0, idle > 0);
    }
}

/// What both the first directory of [`split_and_outside`] and the one
/// outside the tree hold, themselves included.
const HELD: [&str; 5] = ["", "d0", "d0/file", "d1", "d1/file"];

/// `root`, its [`two_directories`], the first holding two directories
/// with a file each ([`HELD`]), a directory outside the tree holding the
/// same names, and a path to move the first to.
fn split_and_outside(dir: &Path) -> (PathBuf, [PathBuf; 2], PathBuf, PathBuf) {
    let root = dir.join("root");
    fs::create_dir(&root).expect("root");
    let both = two_directories(&root);
    let outside = dir.join("outside");
    for at in [&both[0], &outside] {
        for name in ["d0", "d1"] {
            fs::create_dir_all(at.join(name)).expect("dir");
            fs::write(at.join(name).join("file"), "x").expect("file");
        }
    }
    (root, both, outside, dir.join("moved"))
}

/// A directory split off, then swapped for a link before the part is
/// walked: the part is the directory that was opened, and the link's
/// target is never listed or changed.
#[test]
fn a_directory_swapped_for_a_link_after_its_split_is_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, [first, second], outside, moved) = split_and_outside(dir.path());
    let theirs = HELD.map(|name| inode_of(&outside.join(name)));
    let mut seen = Vec::new();
    // One listing open, and no thread waits once `first` was split off:
    // the part's own listing is closed for `d0`'s or `d1`'s, then opened
    // again, beneath its descriptor, while `first` is the link.
    let crew = splitting(&root, 1, 1);
    let changed = crew.work(&root, OTHER, &mut |entry: &Entry<'_>, _| {
        if entry.path == second {
            let mut state = crew.lock();
            assert_eq!(state.parts.len(), 1);
            state.idle = 0;
            swap_for_link(&first, &moved, &outside);
        }
        seen.push(inode(entry));
        Ok(())
    });
    assert!(crew.into_failure().is_none());
    assert_eq!(changed, 2 + HELD.len());
    assert!(!seen.iter().any(|entry| theirs.contains(entry)), "{seen:?}");
    for name in HELD {
        assert!(seen.contains(&inode_of(&moved.join(name))), "{name}");
    }
}

/// A directory swapped for a link, or removed, once given and before its
/// split opens it is skipped, as before its listing in one walk, and
/// both the walk and the crew go on.
#[test]
fn a_directory_gone_before_its_split_is_skipped() {
    for link in [true, false] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, [first, second], outside, moved) = split_and_outside(dir.path());
        fs::write(second.join("file"), "x").expect("file");
        let mut seen = Vec::new();
        let changed = worked(
            splitting(&root, 1, MAX_OPEN),
            &root,
            OTHER,
            &mut |entry: &Entry<'_>, _| {
                if entry.path == first && link {
                    swap_for_link(&first, &moved, &outside);
                } else if entry.path == first {
                    fs::remove_dir_all(&first).expect("remove");
                }
                seen.push(entry.path.clone());
                Ok(())
            },
        )
        .expect("skipped");
        seen.sort();
        let mut expected = [root, first, second.clone(), second.join("file")];
        expected.sort();
        assert_eq!(seen, expected, "link: {link}");
        assert_eq!(changed, 4);
    }
}

/// A part's entry that can't be changed is the whole walk's error, and
/// the parts still waiting are never walked.
#[test]
fn a_failure_in_one_part_stops_the_others() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (root, [first, second], ..) = split_and_outside(dir.path());
    let mut seen = Vec::new();
    let error = worked(
        splitting(&root, 1, MAX_OPEN),
        &root,
        OTHER,
        &mut |entry: &Entry<'_>, _| {
            if entry.path == second {
                return Err(io::Error::from_raw_os_error(1));
            }
            seen.push(entry.path.clone());
            Ok(())
        },
    )
    .expect_err("failed");
    assert_eq!(
        error.to_string(),
        format!(
            "set recursive ownership of {}: set ownership of {}: Operation not permitted (os error 1)",
            root.display(),
            second.display()
        )
    );
    // `first` was split off and still waiting.
    assert_eq!(seen, [root, first]);
}

/// Every entry failing in four threads: one error, the first, and no
/// thread left waiting.
#[test]
fn failures_in_every_thread_give_one_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    varied_tree(dir.path());
    let calls = AtomicUsize::new(0);
    let error = super::ensure_tree(dir.path(), OTHER, &|entry: &Entry<'_>, _| {
        calls.fetch_add(1, Ordering::Relaxed);
        if entry.path == dir.path() {
            return Ok(());
        }
        Err(io::Error::from_raw_os_error(1))
    })
    .expect_err("failed");
    let text = error.to_string();
    let head = format!(
        "set recursive ownership of {0}: set ownership of {0}/",
        dir.path().display()
    );
    assert!(text.starts_with(&head), "{text}");
    assert!(
        text.ends_with(": Operation not permitted (os error 1)"),
        "{text}"
    );
    assert!(calls.into_inner() <= 1 + THREADS);
}

/// A panic in one thread is the caller's, and leaves no thread waiting.
#[test]
fn a_panic_in_a_thread_ends_the_walk() {
    let dir = tempfile::tempdir().expect("tempdir");
    varied_tree(dir.path());
    let walked = std::panic::catch_unwind(|| {
        super::ensure_tree(dir.path(), OTHER, &|entry: &Entry<'_>, _| {
            assert!(!entry.path.ends_with("bottom"), "the invented panic");
            Ok(())
        })
    });
    assert!(walked.is_err());
}

/// An odd root, shared: a missing one counts nothing, a file or a link
/// itself, one below a file is refused.
#[test]
fn a_shared_walk_of_an_odd_root_ends() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("file");
    fs::write(&file, "x").expect("file");
    let link = dir.path().join("link");
    symlink(dir.path(), &link).expect("link");
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).expect("empty");
    let shared = |root: &Path| super::ensure_tree(root, OTHER, &|_: &Entry<'_>, _| Ok(()));
    assert_eq!(shared(&dir.path().join("missing")).expect("missing"), 0);
    for one in [&file, &link, &empty] {
        assert_eq!(shared(one).expect("one"), 1, "{}", one.display());
    }
    assert_eq!(
        shared(&file.join("below")).expect_err("below").to_string(),
        format!(
            "set recursive ownership of {0}: inspect ownership of {0}: Not a directory (os error 20)",
            file.join("below").display()
        )
    );
}

/// The real change on four threads: only the entries with another owner
/// are changed and counted, and a second walk changes none.
#[test]
fn only_wrong_owners_are_changed_and_counted() {
    if !sb_cli_core::testing::root_tests() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    fs::create_dir(&root).expect("root");
    varied_tree(&root);
    let right = [root.join("a/sub"), root.join("b"), root.join("dangling")];
    for path in &right {
        lchown(path, OTHER).expect("lchown");
    }
    let changed = super::ensure_tree(&root, OTHER, &chown).expect("tree");
    assert_eq!(changed, TREE_ENTRIES - right.len());
    for entry in walkdir::WalkDir::new(&root) {
        let entry = entry.expect("entry");
        assert_eq!(ids_of(entry.path()), OTHER, "{}", entry.path().display());
    }
    assert_eq!(super::ensure_tree(&root, OTHER, &chown).expect("again"), 0);
}
