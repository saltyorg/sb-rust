use super::*;

fn paths(dir: &Path) -> FontPaths {
    FontPaths {
        dir: dir.join("fonts"),
        cwd: dir.to_path_buf(),
    }
}

#[test]
fn the_term_font_needs_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(&["-f", "term", "Hi"], b"", &paths(dir.path())).unwrap();
    assert_eq!(out, b"Hi\n");
    let out = run(&["-f", "TERM"], b"a\nb\n", &paths(dir.path())).unwrap();
    assert_eq!(out, b"a\nb\n");
}

#[test]
fn a_missing_font_is_toilets_error_and_says_whether_the_directory_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let err = run(&["-f", "nope", "x"], b"", &paths(dir.path())).unwrap_err();
    assert_eq!(err.code(), 255);
    assert_eq!(err.stderr(), "error: could not load font nope\n");
    assert!(err.fonts_missing());
    assert_eq!(err.missing_dir(), Some(dir.path().join("fonts").as_path()));
    std::fs::create_dir(dir.path().join("fonts")).unwrap();
    let err = run(&["-f", "nope", "x"], b"", &paths(dir.path())).unwrap_err();
    assert!(!err.fonts_missing());
    assert!(err.detail().contains("not found"), "{}", err.detail());
}

#[test]
fn informational_runs_print_and_succeed() {
    let p = FontPaths {
        dir: PathBuf::from("/x"),
        cwd: PathBuf::from("/"),
    };
    assert_eq!(run(&["-I", "1"], b"", &p).unwrap(), b"20201\n");
    assert_eq!(run(&["-I", "2"], b"", &p).unwrap(), b"/x\n");
    assert_eq!(run(&["-I", "3", "-f", "big"], b"", &p).unwrap(), b"big\n");
    assert_eq!(run(&["-w", "7", "-I4"], b"", &p).unwrap(), b"7\n");
    assert_eq!(run(&["-I", "9"], b"", &p).unwrap(), b"");
    assert!(
        run(&["-E", "list"], b"", &p)
            .unwrap()
            .starts_with(b"Available export formats:\n")
    );
    assert!(
        String::from_utf8(run(&["-F", "list"], b"", &p).unwrap())
            .unwrap()
            .contains("\"center\": center the output text\n")
    );
    assert!(
        run(&["-h", "-z"], b"", &p)
            .unwrap()
            .ends_with(USAGE.as_bytes())
    );
}

#[test]
fn refused_exports_and_unknown_filters_fail_as_toilet() {
    let p = FontPaths {
        dir: PathBuf::from("/x"),
        cwd: PathBuf::from("/"),
    };
    for (args, stderr) in [
        (&["-E", "svg"][..], "unknown export format `svg'\n"),
        // toilet 0.3 itself crashes on troff, so no golden has it.
        (&["-E", "troff"][..], "unknown export format `troff'\n"),
        (&["--irc"][..], "unknown export format `irc'\n"),
        (&["--html"][..], "unknown export format `html'\n"),
        (&["-F", "crop:bogus"][..], "unknown filter near `bogus'\n"),
    ] {
        let err = run(args, b"", &p).unwrap_err();
        assert_eq!((err.code(), err.stderr()), (255, stderr), "{args:?}");
    }
    let err = run(&["-z"], b"", &p).unwrap_err();
    assert_eq!(err.code(), 1);
    assert_eq!(err.stdout(), b"Try `toilet --help' for more information.\n");
    assert_eq!(err.stderr(), "toilet: invalid option -- 'z'\n");
    assert_eq!(err.to_string(), "toilet exited with code 1");
}

#[test]
fn arguments_may_be_any_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(&[os(b"-fterm"), os(b"a\xffb")], b"", &paths(dir.path())).unwrap();
    assert_eq!(out, "aÿb\n".as_bytes());
}

#[test]
fn a_banner_past_the_limits_fails() {
    let dir = tempfile::tempdir().unwrap();
    let huge = [b"\x1b[5000000C".as_slice(), b"x"].concat();
    let err = run(
        &[OsStr::new("-fterm"), OsStr::from_bytes(&huge)],
        b"",
        &paths(dir.path()),
    )
    .unwrap_err();
    assert_eq!(err.stderr(), "error: banner too large\n");
}
