use std::os::unix::ffi::OsStrExt as _;

use super::*;

/// The name check by hand answers as regex's match of sb-go's
/// pattern, on every text of up to four of the characters that matter
/// (30,941 of them) and on a few longer names.
#[test]
fn the_name_check_is_sb_gos_pattern() {
    let pattern = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("compiles");
    let parts = [
        "a", "Z", "0", "9", ".", "_", "-", " ", "\n", "é", "/", "+", "\0",
    ];
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..4 {
        last = last
            .iter()
            .flat_map(|text| parts.iter().map(move |part| format!("{text}{part}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    assert_eq!(texts.len(), 30_941);
    texts.extend(
        [
            "sb",
            "sb2",
            "sb-dev",
            "sb_1.2",
            "Sb.Beta-3",
            ".sb",
            "-sb",
            "sb ",
            "sb\u{2212}",
        ]
        .map(String::from),
    );
    for text in &texts {
        assert_eq!(is_name(text), pattern.is_match(text), "{text:?}");
    }
}

#[test]
fn fish_metadata_is_read_as_sb_go_reads_it() {
    let ready = |dir: &str| Ok(Detection::Ready(PathBuf::from(dir)));
    assert_eq!(
        fish_metadata("3.3.1\n/etc/fish\n"),
        ready("/etc/fish/completions")
    );
    assert_eq!(
        fish_metadata("4.2.1\n/etc/fish"),
        ready("/etc/fish/completions")
    );
    assert_eq!(
        fish_metadata("3.10\n/etc/fish\n"),
        ready("/etc/fish/completions")
    );
    assert_eq!(
        fish_metadata("3.7.0-1\n/etc/fish\n"),
        ready("/etc/fish/completions")
    );
    let old = Ok(Detection::Unavailable(
        "Fish 3.3 or newer is required for configuration-free detection".to_owned(),
    ));
    assert_eq!(fish_metadata("3.2.2\n/etc/fish\n"), old);
    assert_eq!(fish_metadata("2.7\n/etc/fish\n"), old);
    for bad in ["", "3.3\n", "3.3\n/etc/fish\nmore\n"] {
        assert_eq!(
            fish_metadata(bad),
            Err("fish returned malformed installation metadata".to_owned()),
            "{bad:?}"
        );
    }
    assert_eq!(
        fish_metadata("three\n/etc/fish\n"),
        Err("fish returned malformed version metadata \"three\"".to_owned())
    );
    for dir in [
        "etc/fish",
        "/",
        "/etc/../fish",
        "/etc//fish",
        "/etc/fish/",
        "/etc/./fish",
    ] {
        assert_eq!(
            fish_metadata(&format!("3.3\n{dir}\n")),
            Err(format!(
                "fish returned an invalid system configuration directory {dir:?}"
            )),
            "{dir}"
        );
    }
}

/// Under `/` every directory holds; under a test root only those
/// inside it, with no `..`.
#[test]
fn a_test_root_holds_only_its_own_directories() {
    assert!(Paths::system().holds(Path::new("/etc/fish/completions")));
    let paths = Paths::under(Path::new("/tmp/root"));
    assert!(paths.holds(Path::new("/tmp/root/etc/fish/completions")));
    assert!(paths.holds(&paths.zsh_dir()));
    assert!(!paths.holds(Path::new("/etc/fish/completions")));
    assert!(!paths.holds(Path::new("/tmp/rootx/completions")));
    assert!(!paths.holds(Path::new("/tmp/root/../etc/completions")));
}

/// sb-go's `identifiesCompletion` cases: each marker for its shell and
/// name only; the old scripts' text needs both its parts.
#[test]
fn sb_and_sb_go_files_are_recognised() {
    let yes =
        |data: &str, shell, name| assert!(identifies(data.as_bytes(), shell, name), "{data:?}");
    let no = |data: &str, shell, name| {
        assert!(!identifies(data.as_bytes(), shell, name), "{data:?}");
    };
    yes("x\n# sb completion zsh old\n", Shell::Zsh, "old");
    no("# sb completion zsh old\n", Shell::Bash, "old");
    no("# sb completion zsh older\n", Shell::Zsh, "old");
    no("# sb completion zsh old", Shell::Zsh, "old");
    yes("# sb-go completion fish sbx\n", Shell::Fish, "sbx");
    no("# sb-go completion fish sbx2\n", Shell::Fish, "sbx");
    yes(
        "# sb-go managed completion v1 bash sbx 0123\n",
        Shell::Bash,
        "sbx",
    );
    no(
        "# sb-go managed completion v1 bash sbx\n",
        Shell::Bash,
        "sbx",
    );
    let custom = "# Custom tag completion for 'install' command with comma-separated support\n";
    yes(
        &format!("{custom}_sbx_custom_install_tags() {{"),
        Shell::Fish,
        "sbx",
    );
    no(custom, Shell::Zsh, "sbx");
    no("_sbx_custom_install_tags() {", Shell::Zsh, "sbx");
    yes(
        "# bash completion for sbx -*- shell-script -*-\n_sbx_install_completion() {",
        Shell::Bash,
        "sbx",
    );
    no("# bash completion for sbx -*-\n", Shell::Bash, "sbx");
    no(
        "x# bash completion for sbx \n_sbx_install_completion()",
        Shell::Bash,
        "sbx",
    );
    no(
        "# bash completion for sbx \n_sbx_install_completion()",
        Shell::Zsh,
        "sbx",
    );
    yes(
        "#compdef sbx\n\n# sbx zsh completion script\n_sbx_install_tags() {",
        Shell::Zsh,
        "sbx",
    );
    no(
        "#compdef sbx\n# sbx zsh completion script\n_sbx_install_tags()",
        Shell::Zsh,
        "sbx",
    );
    no(
        "#compdef sbx\n\n# sbx zsh completion script\n",
        Shell::Zsh,
        "sbx",
    );
    no("", Shell::Fish, "sbx");
}

#[test]
fn a_files_name_is_sb_gos_alias() {
    assert_eq!(alias_from_file(Shell::Bash, "sbx.bash", false), Some("sbx"));
    assert_eq!(alias_from_file(Shell::Bash, "sbx", false), None);
    assert_eq!(alias_from_file(Shell::Bash, ".bash", false), None);
    assert_eq!(alias_from_file(Shell::Bash, "sbx", true), Some("sbx"));
    assert_eq!(alias_from_file(Shell::Zsh, "_sbx", false), Some("sbx"));
    assert_eq!(alias_from_file(Shell::Zsh, "_", true), None);
    assert_eq!(alias_from_file(Shell::Zsh, "sbx", false), None);
    assert_eq!(alias_from_file(Shell::Fish, "sbx.fish", false), Some("sbx"));
    assert_eq!(alias_from_file(Shell::Fish, "sbx", false), None);
    assert_eq!(legacy_file_name(Shell::Bash, "sbx"), "sbx");
    assert_eq!(legacy_file_name(Shell::Zsh, "sbx"), "_sbx");
}

/// A live executable is an executable regular file of that name in the
/// bin directories or sb's own; a plain file or a directory isn't.
#[test]
fn a_live_executable_is_an_executable_file() {
    let root = tempfile::tempdir().expect("temp dir");
    let paths = Paths::under(root.path());
    let own = root.path().join("own");
    std::fs::create_dir_all(root.path().join("usr/bin/dir")).expect("dirs");
    std::fs::create_dir_all(&own).expect("own");
    let write = |path: &Path, mode| {
        std::fs::write(path, "").expect("write");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    write(&root.path().join("usr/bin/plain"), 0o644);
    write(&root.path().join("usr/bin/live"), 0o755);
    write(&own.join("mine"), 0o700);
    assert_eq!(name_in_use(&paths, &own, "live"), Ok(true));
    assert_eq!(name_in_use(&paths, &own, "mine"), Ok(true));
    assert_eq!(name_in_use(&paths, &own, "plain"), Ok(false));
    assert_eq!(name_in_use(&paths, &own, "dir"), Ok(false));
    assert_eq!(name_in_use(&paths, &own, "none"), Ok(false));
    assert_eq!(
        name_in_use(&paths, &root.path().join("usr/bin"), "mine"),
        Ok(false)
    );
    // A directory that is a file: an error, not "not installed".
    assert_eq!(
        name_in_use(&paths, &root.path().join("usr/bin/plain"), "mine"),
        Err("Not a directory (os error 20)".to_owned())
    );
}

/// A path the stubs can't carry as it is fails the install.
#[test]
fn only_paths_the_stubs_carry() {
    assert_eq!(carried(Path::new("/usr/local/bin/sb")), Ok(()));
    assert_eq!(carried(Path::new("/opt/sb-2.0/s_b+x")), Ok(()));
    for bad in [
        "/opt/$(touch x)/sb",
        "/opt/my dir/sb",
        "/opt/a'b/sb",
        "/opt/`x`/sb",
    ] {
        assert_eq!(
            carried(Path::new(bad)),
            Err(format!("invalid executable path {bad:?}")),
            "{bad}"
        );
    }
    let not_utf8 = std::ffi::OsStr::from_bytes(b"/opt/\xff/sb");
    assert!(carried(Path::new(not_utf8)).is_err());
}

#[test]
fn file_names_and_markers_are_sb_gos_shape() {
    assert_eq!(file_name(Shell::Bash, "sb"), "sb.bash");
    assert_eq!(file_name(Shell::Zsh, "sb"), "_sb");
    assert_eq!(file_name(Shell::Fish, "sb"), "sb.fish");
    assert_eq!(
        marker(Shell::Zsh, "invented-sb"),
        "# sb completion zsh invented-sb\n"
    );
}

/// A root for [`names`]: `files` are executables (`#!/bin/sh`),
/// `links` symlinks `(link, target)`, all under the root.
fn names_root(files: &[&str], links: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    for file in files {
        let path = root.path().join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(&path, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    for (link, target) in links {
        let path = root.path().join(link);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::os::unix::fs::symlink(root.path().join(target), &path).expect("link");
    }
    root
}

/// [`names`] for the executable `exe` under `root`, invoked as
/// `invoked`: each name and its path relative to the root.
fn named(root: &Path, invoked: &str, exe: &str) -> Result<Vec<(String, String)>, String> {
    let names = names(&Paths::under(root), invoked, &root.join(exe))?;
    Ok(names
        .into_iter()
        .map(|name| {
            let path = name.path.strip_prefix(root).unwrap_or(&name.path);
            (name.name, path.display().to_string())
        })
        .collect())
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(name, path)| ((*name).to_owned(), (*path).to_owned()))
        .collect()
}

/// A build whose file is named `sb`, run through a symlink `sb3`:
/// only `sb3`, calling the symlink; the real file's name is no name
/// by itself (spec, "Names"; the maintainer, 2026-11-28).
#[test]
fn a_symlink_run_is_named_by_itself_only() {
    let root = names_root(&["opt/x/sb"], &[("usr/local/bin/sb3", "opt/x/sb")]);
    assert_eq!(
        named(root.path(), "sb3", "opt/x/sb"),
        Ok(pairs(&[("sb3", "usr/local/bin/sb3")]))
    );
    // Each bin directory is looked in, not only the first: a symlink
    // in /usr/bin, with none of its name in /usr/local/bin.
    let root = names_root(
        &["opt/x/sb", "usr/local/bin/other"],
        &[("usr/bin/sb3", "opt/x/sb")],
    );
    assert_eq!(
        named(root.path(), "sb3", "opt/x/sb"),
        Ok(pairs(&[("sb3", "usr/bin/sb3")]))
    );
}

/// sb-rust installed over sb-go at `usr/local/bin/sb`, as install.sh
/// does, and run as `sb`: `sb`, calling `usr/local/bin/sb`.
#[test]
fn sb_over_sb_go_is_named_sb() {
    let root = names_root(&["usr/local/bin/sb"], &[]);
    assert_eq!(
        named(root.path(), "sb", "usr/local/bin/sb"),
        Ok(pairs(&[("sb", "usr/local/bin/sb")]))
    );
}

/// Only the name sb was started as: an invented second name, a
/// symlink to sb in the bin directories, gets no file from a run as
/// `sb`, and `sb` none from a run as the second name.
#[test]
fn only_the_started_name_is_named() {
    let root = names_root(
        &["usr/local/bin/sb"],
        &[("usr/local/bin/invented-sb", "usr/local/bin/sb")],
    );
    assert_eq!(
        named(root.path(), "sb", "usr/local/bin/sb"),
        Ok(pairs(&[("sb", "usr/local/bin/sb")]))
    );
    assert_eq!(
        named(root.path(), "invented-sb", "usr/local/bin/sb"),
        Ok(pairs(&[("invented-sb", "usr/local/bin/invented-sb")]))
    );
}

/// A separate executable `usr/local/bin/sb` (sb-go's) is never named:
/// run as `sb3`, `sb3`; run as the build itself (`sb`, from outside
/// the bin directories), the guard's one refusal, whatever links to
/// the build exist. The first entry in the directories' order
/// decides: a symlink to sb in /usr/bin behind sb-go's
/// /usr/local/bin/sb leaves `sb` sb-go's.
#[test]
fn another_programs_name_is_never_named() {
    let refused = Err(
        "no completion name for this sb: sb in /usr/local/bin, /usr/bin or /bin is another program"
            .to_owned(),
    );
    let root = names_root(
        &["opt/x/sb", "usr/local/bin/sb"],
        &[("usr/local/bin/sb3", "opt/x/sb")],
    );
    assert_eq!(
        named(root.path(), "sb3", "opt/x/sb"),
        Ok(pairs(&[("sb3", "usr/local/bin/sb3")]))
    );
    assert_eq!(named(root.path(), "sb", "opt/x/sb"), refused);
    let root = names_root(
        &["opt/x/sb", "usr/local/bin/sb"],
        &[("usr/bin/sb", "opt/x/sb")],
    );
    assert_eq!(named(root.path(), "sb", "opt/x/sb"), refused);
}

/// A run outside the bin directories (`./target/release/sb`) names
/// itself, calling its own path, where no entry there holds its name,
/// links to it there or in its own directory left alone; a dangling
/// entry holds the name; an entry that can't be looked at is an
/// error, not a free name.
#[test]
fn a_run_outside_the_bin_directories_names_itself_where_free() {
    let root = names_root(
        &["opt/x/sb"],
        &[
            ("opt/x/invented-sb", "opt/x/sb"),
            ("usr/local/bin/sb3", "opt/x/sb"),
        ],
    );
    let real = std::fs::canonicalize(root.path().join("opt/x/sb")).expect("real");
    let real = real.strip_prefix(root.path()).unwrap_or(&real);
    assert_eq!(
        named(root.path(), "sb", "opt/x/sb"),
        Ok(pairs(&[("sb", &real.display().to_string())]))
    );
    let root = names_root(&["opt/x/sb"], &[("bin/sb", "missing")]);
    assert!(named(root.path(), "sb", "opt/x/sb").is_err());
    let long = "s".repeat(300);
    let err = named(root.path(), &long, "opt/x/sb").expect_err("too long");
    assert!(err.starts_with("inspect "), "{err}");
    assert!(err.ends_with("File name too long (os error 36)"), "{err}");
}

fn name(name: &str, path: &str) -> Name {
    Name {
        name: name.to_owned(),
        path: PathBuf::from(path),
    }
}

/// The marker first, or after zsh's `#compdef`; the stub calls the
/// name's own path; bash's file registers that name only.
#[test]
fn content_is_the_marker_and_claps_stub() {
    let invented = name("invented-sb", "/usr/bin/invented-sb");
    let sb = name("sb", "/usr/local/bin/sb");
    let text = |shell, name| String::from_utf8(content(shell, name)).expect("UTF-8");
    let zsh = text(Shell::Zsh, &invented);
    assert!(
        zsh.starts_with("#compdef invented-sb\n# sb completion zsh invented-sb\n"),
        "{zsh}"
    );
    assert!(zsh.contains("/usr/bin/invented-sb"), "{zsh}");
    let fish = text(Shell::Fish, &sb);
    assert!(
        fish.starts_with("# sb completion fish sb\ncomplete "),
        "{fish}"
    );
    assert!(fish.contains("/usr/local/bin/sb"), "{fish}");
    let bash = text(Shell::Bash, &sb);
    assert!(bash.starts_with("# sb completion bash sb\n"), "{bash}");
    assert_eq!(bash.matches("# sb completion").count(), 1, "{bash}");
    assert_eq!(bash.matches("complete -o").count(), 2, "{bash}");
    assert!(bash.contains("_clap_complete_sb sb\n"), "{bash}");
    assert!(bash.contains("/usr/local/bin/sb"), "{bash}");
}

#[test]
fn lines_are_sb_gos_texts() {
    let path = PathBuf::from("/x/sb.bash");
    let cases = [
        (
            Line::Installed {
                shell: Shell::Bash,
                path: path.clone(),
            },
            "Installed bash completion: /x/sb.bash",
        ),
        (
            Line::Skipped {
                shell: Shell::Zsh,
                reason: "why".to_owned(),
            },
            "Skipped zsh completion: why",
        ),
        (
            Line::Preserved {
                shell: Shell::Fish,
                path: path.clone(),
                reason: "why".to_owned(),
            },
            "Preserved fish completion: /x/sb.bash; why",
        ),
        (
            Line::RemovedObsolete {
                shell: Shell::Bash,
                path: path.clone(),
            },
            "Removed obsolete bash completion: /x/sb.bash",
        ),
        (
            Line::RemovedOld { path },
            "Removed old completion: /x/sb.bash",
        ),
        (
            Line::Failed {
                shell: Shell::Fish,
                reason: "why".to_owned(),
            },
            "Failed fish completion: why",
        ),
    ];
    for (line, text) in cases {
        assert_eq!(line.to_string(), text);
    }
}

/// Missing directories are made 0755 (the umask, the process's, is
/// the test's: sb's binary test runs under 0077); an existing one is
/// kept; a file in the way fails.
#[test]
fn directories_are_made_0755() {
    let root = tempfile::tempdir().expect("temp dir");
    let dir = root.path().join("a/b/c");
    ensure_dir(&dir).expect("made");
    for path in [root.path().join("a"), root.path().join("a/b"), dir.clone()] {
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "{}", path.display());
    }
    ensure_dir(&dir).expect("kept");
    std::fs::write(root.path().join("file"), "").expect("file");
    let err = ensure_dir(&root.path().join("file")).expect_err("not a dir");
    assert!(err.to_string().contains("is not a directory"), "{err}");
    // Under a file: mkdir's own error, with the path it was for.
    let under = root.path().join("file/sub");
    let err = ensure_dir(&under).expect_err("under a file");
    assert_eq!(
        err.to_string(),
        format!(
            "create completion directory {}: Not a directory (os error 20)",
            under.display()
        )
    );
}

/// The test's child: the directories to make under the umask its
/// parent set.
const UMASK_CHILD: &str = "SB_COMPLETION_TEST_UMASK_CHILD";

/// Deep missing parents are all made, each 0755, in one pass, under a
/// 0077 umask. The umask is set in a child (this test, run again by
/// itself under `sh -c 'umask 077; exec ...'`, as sb-ansible's cache
/// test does): a umask is the process's, and the other tests' threads
/// share it.
#[test]
fn deep_missing_parents_are_made_0755_under_any_umask() {
    // This test's own switch to its child, set below; not the host's.
    if let Some(dir) = std::env::var_os(UMASK_CHILD) {
        ensure_dir(Path::new(&dir)).expect("made");
        return;
    }
    let root = tempfile::tempdir().expect("temp dir");
    let mut dir = root.path().to_path_buf();
    let mut levels = Vec::new();
    for level in 0..64 {
        dir.push(format!("d{level}"));
        levels.push(dir.clone());
    }
    let child = std::process::Command::new("sh")
        .args(["-c", r#"umask 077; exec "$0" "$@""#])
        .arg(std::env::current_exe().expect("this test"))
        .args([
            "--exact",
            "install::tests::deep_missing_parents_are_made_0755_under_any_umask",
            "--quiet",
        ])
        .env(UMASK_CHILD, &dir)
        .output()
        .expect("the child");
    assert!(child.status.success(), "{child:?}");
    for path in levels {
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "{}", path.display());
    }
}

/// A relative path with no parent there is mkdir's own error.
#[test]
fn a_path_with_nothing_above_fails() {
    let err = ensure_dir(Path::new("")).expect_err("nothing");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

/// The cleanup's read: a regular file's bytes; a symbolic link, a
/// FIFO (at once, never blocking) and a file over the cap are
/// skipped with why; a file of exactly the cap is read; a missing one
/// is an error.
#[test]
fn the_cleanups_read_skips_what_it_must_not_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("plain"), "# sb completion bash x\n").expect("plain");
    assert_eq!(
        read_candidate(&at("plain")).expect("read"),
        Candidate::Read(b"# sb completion bash x\n".to_vec())
    );
    std::os::unix::fs::symlink(at("plain"), at("link")).expect("link");
    assert_eq!(
        read_candidate(&at("link")).expect("read"),
        Candidate::Skipped("not read: a symbolic link".to_owned())
    );
    rustix::fs::mknodat(
        rustix::fs::CWD,
        at("fifo"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o644),
        0,
    )
    .expect("fifo");
    assert_eq!(
        read_candidate(&at("fifo")).expect("read"),
        Candidate::Skipped("not read: not a regular file".to_owned())
    );
    std::fs::write(at("full"), vec![b'#'; MAX_FILE_BYTES]).expect("full");
    assert_eq!(
        read_candidate(&at("full")).expect("read"),
        Candidate::Read(vec![b'#'; MAX_FILE_BYTES])
    );
    std::fs::write(at("over"), vec![b'#'; MAX_FILE_BYTES + 1]).expect("over");
    assert_eq!(
        read_candidate(&at("over")).expect("read"),
        Candidate::Skipped(format!("not read: bigger than {MAX_FILE_BYTES} bytes"))
    );
    let err = read_candidate(&at("missing")).expect_err("missing");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

/// The file is written whole, 0644, and replaces the old one; no
/// temporary file is left.
#[test]
fn writes_are_atomic_and_0644() {
    let root = tempfile::tempdir().expect("temp dir");
    let path = root.path().join("sb.bash");
    std::fs::write(&path, "old").expect("old");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    write_atomic(&path, b"new").expect("written");
    assert_eq!(std::fs::read(&path).expect("read"), b"new");
    let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    assert_eq!(std::fs::read_dir(root.path()).expect("list").count(), 1);
    let missing = root.path().join("no/such/sb.bash");
    assert!(write_atomic(&missing, b"x").is_err());
}

#[test]
fn write_atomic_skips_unchanged_0644_file_but_replaces_wrong_mode_or_symlink() {
    use std::os::unix::fs::MetadataExt as _;

    let root = tempfile::tempdir().expect("temp dir");
    let path = root.path().join("sb.bash");
    write_atomic(&path, b"same").expect("initial");
    let ino = std::fs::symlink_metadata(&path).expect("meta").ino();
    // Identical regular 0644 file: skipped in place (same inode).
    write_atomic(&path, b"same").expect("skip");
    assert_eq!(std::fs::symlink_metadata(&path).expect("meta").ino(), ino);
    // Wrong permissions: replaced and restored to 0644.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    write_atomic(&path, b"same").expect("fix mode");
    let meta = std::fs::symlink_metadata(&path).expect("meta");
    assert_eq!(meta.permissions().mode() & 0o7777, 0o644);
    assert_ne!(meta.ino(), ino);
    // Symlink to identical target: replaced with a regular file.
    let target = root.path().join("target");
    std::fs::write(&target, b"same").expect("target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let link = root.path().join("link.bash");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    write_atomic(&link, b"same").expect("replace link");
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("meta")
            .file_type()
            .is_file()
    );
}
