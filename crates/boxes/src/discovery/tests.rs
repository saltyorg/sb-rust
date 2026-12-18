use super::*;

fn lookup(root: &Path) -> Lookup {
    Lookup {
        boxes: None,
        home: None,
        xdg_config_home: None,
        global_file: root.join("etc/boxes/boxes-config"),
        global_dirs: vec![
            root.join("etc/xdg/boxes"),
            root.join("usr/local/share/boxes"),
            root.join("usr/share/boxes"),
        ],
    }
}

fn put(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x").unwrap();
}

fn found(l: &Lookup) -> Result<OsString, NotFound> {
    let mut msgs = Messages::new(String::new(), false);
    discover(l, &mut msgs)
}

#[test]
fn each_step_in_boxes_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut l = lookup(root);
    assert_eq!(found(&l), Err(NotFound::Nowhere));
    // Later steps first, so each new one must win over them.
    put(&root.join("usr/share/boxes/boxes"));
    assert_eq!(found(&l).unwrap(), root.join("usr/share/boxes/boxes"));
    put(&root.join("usr/local/share/boxes/boxes-config"));
    assert_eq!(
        found(&l).unwrap(),
        root.join("usr/local/share/boxes/boxes-config")
    );
    put(&root.join("etc/xdg/boxes/box-designs"));
    assert_eq!(found(&l).unwrap(), root.join("etc/xdg/boxes/box-designs"));
    put(&root.join("etc/boxes/boxes-config"));
    assert_eq!(found(&l).unwrap(), root.join("etc/boxes/boxes-config"));
    l.home = Some(root.join("home"));
    put(&root.join("home/.config/boxes/.boxes"));
    assert_eq!(found(&l).unwrap(), root.join("home/.config/boxes/.boxes"));
    l.xdg_config_home = Some(root.join("xdg"));
    put(&root.join("xdg/boxes/boxes"));
    assert_eq!(found(&l).unwrap(), root.join("xdg/boxes/boxes"));
    put(&root.join("home/box-designs"));
    assert_eq!(found(&l).unwrap(), root.join("home/box-designs"));
    put(&root.join("home/.boxes"));
    assert_eq!(found(&l).unwrap(), root.join("home/.boxes"));
    l.boxes = Some(root.join("usr/share/boxes"));
    assert_eq!(found(&l).unwrap(), root.join("usr/share/boxes/boxes"));
}

#[test]
fn boxes_names_nothing_or_an_empty_directory() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = lookup(dir.path());
    put(&dir.path().join("etc/boxes/boxes-config"));
    l.boxes = Some(dir.path().join("nowhere"));
    let mut msgs = Messages::new(String::new(), false);
    assert_eq!(discover(&l, &mut msgs), Err(NotFound::FromBoxes));
    let shown = dir.path().join("nowhere").display().to_string();
    assert_eq!(
        msgs.lines(),
        vec![format!(
            "boxes: Couldn't find config file at '{shown}' from BOXES environment variable"
        )]
    );
    l.boxes = Some(dir.path().join("etc/xdg"));
    std::fs::create_dir_all(dir.path().join("etc/xdg")).unwrap();
    let mut msgs = Messages::new(String::new(), false);
    assert_eq!(discover(&l, &mut msgs), Err(NotFound::FromBoxes));
    assert!(msgs.lines()[0].contains("Couldn't find config file in directory"));
}

#[test]
fn a_directory_named_like_a_config_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = lookup(dir.path());
    std::fs::create_dir_all(dir.path().join("home/.boxes")).unwrap();
    put(&dir.path().join("home/boxes"));
    l.home = Some(dir.path().join("home/"));
    assert_eq!(found(&l).unwrap(), dir.path().join("home/boxes"));
    l.home = Some(PathBuf::new());
    assert_eq!(
        found(&l),
        Err(NotFound::Nowhere),
        "an empty HOME opens nothing"
    );
}

#[test]
fn global_only_for_parent_global() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = lookup(dir.path());
    l.home = Some(dir.path().join("home"));
    put(&dir.path().join("home/.boxes"));
    assert_eq!(global(&l), None);
    put(&dir.path().join("usr/share/boxes/.boxes"));
    assert_eq!(
        global(&l).unwrap(),
        dir.path().join("usr/share/boxes/.boxes")
    );
}

#[test]
fn reading_keeps_to_regular_files_and_the_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("c");
    std::fs::write(&file, "BOX x").unwrap();
    assert_eq!(read_config(&file).unwrap(), b"BOX x");
    assert_eq!(read_config(dir.path()), Err(Unread::Unreadable));
    assert_eq!(
        read_config(&dir.path().join("none")),
        Err(Unread::Unreadable)
    );
    let big = std::fs::File::create(dir.path().join("big")).unwrap();
    big.set_len(MAX_CONFIG_BYTES + 1).unwrap();
    assert_eq!(read_config(&dir.path().join("big")), Err(Unread::TooLarge));
    let edge = std::fs::File::create(dir.path().join("edge")).unwrap();
    edge.set_len(MAX_CONFIG_BYTES).unwrap();
    assert_eq!(
        read_config(&dir.path().join("edge")).unwrap().len(),
        4 * 1024 * 1024
    );
}

/// The buffer is sized once, from the file's size.
#[test]
fn a_config_is_read_into_a_buffer_of_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("c");
    std::fs::write(&file, "BOX x\n".repeat(100)).unwrap();
    let read = read_config(&file).unwrap();
    assert_eq!((read.len(), read.capacity()), (600, 600));
}

#[test]
fn a_fifo_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    assert!(!can_read_file(fifo.as_os_str()));
    assert_eq!(read_config(&fifo), Err(Unread::Unreadable));
}

#[test]
fn a_link_to_a_fifo_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let link = dir.path().join("boxes");
    std::os::unix::fs::symlink(&fifo, &link).unwrap();
    assert!(!can_read_file(link.as_os_str()));
    assert_eq!(read_config(&link), Err(Unread::Unreadable));
    let file = dir.path().join("real");
    std::fs::write(&file, "x").unwrap();
    let to_file = dir.path().join("to-file");
    std::os::unix::fs::symlink(&file, &to_file).unwrap();
    assert_eq!(
        read_config(&to_file).unwrap(),
        b"x",
        "a link to a file is read"
    );
}

#[test]
fn combine_adds_one_slash() {
    assert_eq!(combine(OsStr::new("/a"), "b"), "/a/b");
    assert_eq!(combine(OsStr::new("/a/"), "b"), "/a/b");
}
