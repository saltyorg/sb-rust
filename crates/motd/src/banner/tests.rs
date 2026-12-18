use super::*;

/// A temporary host: a font directory holding an invented one-row font
/// `inv.flf` (each glyph its own character) and the empty `big.flf`,
/// `big.tlf`, `mono9.tlf`, a `notes.txt` and a directory `dir.flf` for
/// the checks; a working directory; and a boxes config with an
/// invented `peek`.
struct Host {
    dir: tempfile::TempDir,
    tools: Tools,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fonts = dir.path().join("figlet");
        std::fs::create_dir(&fonts).unwrap();
        for name in ["big.flf", "big.tlf", "mono9.tlf", "notes.txt"] {
            std::fs::write(fonts.join(name), "").unwrap();
        }
        std::fs::create_dir(fonts.join("dir.flf")).unwrap();
        let mut font = String::from("flf2a$ 1 1 3 -1 0\n");
        for code in 32u8..127 {
            match code {
                b' ' => font.push_str("$@\n"),
                b'@' => font.push_str("@#\n"),
                _ => {
                    font.push(char::from(code));
                    font.push_str("@\n");
                }
            }
        }
        font.push_str(&"?@\n".repeat(7));
        std::fs::write(fonts.join("inv.flf"), font).unwrap();
        let here = dir.path().join("here");
        std::fs::create_dir(&here).unwrap();
        let config = dir.path().join("boxes-config");
        std::fs::write(
            &config,
            "BOX peek\nsample\n  x\nends\nshapes {\n  nw (\"+\") n (\"-\") ne (\"+\")\n  \
             e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\")\n}\n\
             elastic (n, e, s, w)\nEND peek\n",
        )
        .unwrap();
        let tools = Tools {
            fonts: FontPaths {
                dir: fonts,
                cwd: here,
            },
            boxes: sb_boxes::Lookup {
                boxes: None,
                home: None,
                xdg_config_home: None,
                global_file: config,
                global_dirs: Vec::new(),
            },
        };
        Self { dir, tools }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

fn titled(kind: &str) -> Banner {
    Banner {
        title: "Saltbox".into(),
        kind: kind.into(),
        font: "inv".into(),
        ..Banner::default()
    }
}

async fn drawn(banner: &Banner, host: &Host) -> Drawn {
    let file = read_file(banner).unwrap();
    draw(banner, file, &host.tools, false).await
}

const BOXED: &str =
    "+-----------------------+\n|        Saltbox        |\n+-----------------------+\n";

#[tokio::test]
async fn the_title_goes_through_toilet_then_boxes() {
    let host = Host::new();
    let drawn = drawn(&titled("peek"), &host).await;
    assert_eq!(drawn.text, format!("{BOXED}\n"));
    assert_eq!(drawn.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn type_none_or_empty_is_toilet_alone() {
    let host = Host::new();
    for kind in ["none", ""] {
        let drawn = drawn(&titled(kind), &host).await;
        assert_eq!(drawn.text, "Saltbox\n\n", "{kind:?}");
        assert_eq!(drawn.warnings, Vec::<String>::new());
    }
}

/// A title that starts with `-` is drawn as written, never read as one
/// of toilet's options (Difference 45).
#[tokio::test]
async fn a_title_starting_with_a_dash_is_drawn_as_written() {
    let host = Host::new();
    for title in ["-h", "--version", "--", "-w 1", "--- Saltbox ---"] {
        let banner = Banner {
            title: title.into(),
            ..titled("none")
        };
        let drawn = drawn(&banner, &host).await;
        assert_eq!(drawn.text, format!("{title}\n\n"), "{title:?}");
        assert_eq!(drawn.warnings, Vec::<String>::new(), "{title:?}");
    }
}

/// No font directory (no figlet, no toilet-fonts): sb-go's fallback,
/// with a warning naming what is missing (Difference 44).
#[tokio::test]
async fn no_fonts_is_the_fallback_naming_the_directory() {
    let mut host = Host::new();
    host.tools.fonts.dir = host.path("no-figlet");
    let drawn = drawn(&titled("peek"), &host).await;
    assert_eq!(drawn.text, "--- Saltbox ---\n\n");
    assert_eq!(
        drawn.warnings,
        [format!(
            "no fonts in {}, using fallback banner",
            host.path("no-figlet").display()
        )]
    );
}

/// No boxes config anywhere: toilet's banner alone, with a warning
/// (Difference 44).
#[tokio::test]
async fn no_boxes_config_is_toilet_alone_with_a_warning() {
    let mut host = Host::new();
    host.tools.boxes.global_file = host.path("no-boxes-config");
    let drawn = drawn(&titled("peek"), &host).await;
    assert_eq!(drawn.text, "Saltbox\n\n");
    assert_eq!(
        drawn.warnings,
        ["no boxes config file found, using toilet only"]
    );
}

/// A font that doesn't load: toilet's own message and exit code, in
/// the failing child's warnings.
#[tokio::test]
async fn a_failing_toilet_is_the_fallback_with_its_output() {
    let host = Host::new();
    let nope = |kind: &str| Banner {
        font: "nope".into(),
        ..titled(kind)
    };
    let alone = drawn(&nope("none"), &host).await;
    assert_eq!(alone.text, "--- Saltbox ---\n\n");
    assert_eq!(
        alone.warnings,
        [
            "Error creating banner: toilet -f nope Saltbox exited with code 255",
            "Command output: error: could not load font nope\n"
        ]
    );
    let boxed = drawn(&nope("peek"), &host).await;
    assert_eq!(boxed.text, "--- Saltbox ---\n\n");
    assert_eq!(
        boxed.warnings,
        ["Error running toilet: toilet -f nope Saltbox exited with code 255"]
    );
}

/// A design the host's file lacks: boxes' own message and exit code.
#[tokio::test]
async fn a_failing_boxes_is_the_fallback_with_its_stderr() {
    let host = Host::new();
    let drawn = drawn(&titled("xes"), &host).await;
    assert_eq!(drawn.text, "--- Saltbox ---\n\n");
    assert_eq!(
        drawn.warnings[0],
        "Error running boxes: boxes -d xes -a hc -p h8 exited with code 1"
    );
    assert_eq!(
        drawn.warnings[1],
        "Boxes stderr: boxes: unknown box design -- xes\n"
    );
}

/// Escape sequences in a boxed title follow sb's colour decision
/// (Difference 41).
#[tokio::test]
async fn the_box_keeps_escapes_only_with_colour() {
    let host = Host::new();
    let banner = Banner {
        title: "\x1b[31mred\x1b[0m".into(),
        font: "term".into(),
        ..titled("peek")
    };
    let plain = draw(&banner, None, &host.tools, false).await;
    assert!(!plain.text.contains('\x1b'), "{:?}", plain.text);
    let coloured = draw(&banner, None, &host.tools, true).await;
    assert!(coloured.text.contains("\x1b[0;31m"), "{:?}", coloured.text);
}

#[tokio::test]
async fn no_title_and_no_file_is_no_banner() {
    let host = Host::new();
    let drawn = drawn(&Banner::default(), &host).await;
    assert_eq!(drawn, Drawn::default());
}

#[tokio::test]
async fn a_banner_file_is_printed_raw_without_toilet_arguments() {
    let host = Host::new();
    std::fs::write(host.path("banner"), "\x1b[1mArt\x1b[0m\n").unwrap();
    let banner = Banner {
        file: host.path("banner").display().to_string(),
        ..titled("peek")
    };
    let drawn = drawn(&banner, &host).await;
    assert_eq!(drawn.text, "\x1b[1mArt\x1b[0m\n\n");
    assert_eq!(drawn.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn a_banner_file_goes_through_toilet_with_shlex_split_arguments() {
    let host = Host::new();
    std::fs::write(host.path("banner"), "Hello\n").unwrap();
    let banner = Banner {
        file: host.path("banner").display().to_string(),
        file_toilet: r#"-f 'inv' -F "crop:border""#.into(),
        ..titled("peek")
    };
    let drawn = drawn(&banner, &host).await;
    assert_eq!(
        drawn.text,
        "\u{250c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2510}\n\u{2502}Hello\u{2502}\n\u{2514}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2518}\n\n"
    );
    assert_eq!(drawn.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn a_banner_file_falls_back_to_its_text() {
    let mut host = Host::new();
    std::fs::write(host.path("banner"), "Hello\n").unwrap();
    let banner_file = host.path("banner").display().to_string();
    let with = |args: &str| Banner {
        file: banner_file.clone(),
        file_toilet: args.into(),
        ..Banner::default()
    };
    let unterminated = drawn(&with("-f 'inv"), &host).await;
    assert_eq!(unterminated.text, "Hello\n\n");
    assert_eq!(
        unterminated.warnings,
        ["Error parsing banner-file-toilet args: unterminated escape or quote"]
    );
    let failed = drawn(&with("-f nope"), &host).await;
    assert_eq!(failed.text, "Hello\n\n");
    assert_eq!(
        failed.warnings,
        [
            "Error creating banner from file: toilet -f nope exited with code 255",
            "Command output: error: could not load font nope\n"
        ]
    );
    let refused = drawn(&with("-E svg"), &host).await;
    assert_eq!(
        refused.warnings[1],
        "Command output: unknown export format `svg'\n"
    );
    host.tools.fonts.dir = host.path("no-figlet");
    let missing = drawn(&with("-f inv"), &host).await;
    assert_eq!(missing.text, "Hello\n\n");
    assert_eq!(
        missing.warnings,
        [format!(
            "no fonts in {}, cannot process banner file",
            host.path("no-figlet").display()
        )]
    );
}

#[test]
fn an_unreadable_banner_file_is_sb_gos_error() {
    let host = Host::new();
    let missing = host.path("missing").display().to_string();
    let banner = Banner {
        file: missing.clone(),
        ..Banner::default()
    };
    let err = read_file(&banner).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("could not read banner file '{missing}': No such file or directory (os error 2)")
    );
    let folder = Banner {
        file: host.dir.path().display().to_string(),
        ..Banner::default()
    };
    let err = read_file(&folder).unwrap_err().to_string();
    assert!(
        err.starts_with(&format!(
            "could not read banner file '{}': ",
            host.dir.path().display()
        )),
        "{err}"
    );
    assert_eq!(read_file(&Banner::default()).unwrap(), None);
    let big = host.path("big");
    std::fs::write(&big, vec![b'x'; sb_cli_core::config::MAX_FILE_BYTES + 1]).unwrap();
    let banner = Banner {
        file: big.display().to_string(),
        ..Banner::default()
    };
    assert_eq!(
        read_file(&banner).unwrap_err().to_string(),
        format!(
            "could not read banner file '{}': larger than 1 MiB",
            big.display()
        )
    );
}

/// Any file sb-go's `os.ReadFile` read: `/dev/null` is an empty
/// banner, a FIFO with no writer reads as empty (opened without
/// blocking), and bytes that aren't UTF-8 pass to toilet as they are
/// and show as U+FFFD raw (Difference 29).
#[tokio::test]
async fn any_readable_banner_file_is_shown() {
    let host = Host::new();
    let with = |file: &Path, args: &str| Banner {
        file: file.display().to_string(),
        file_toilet: args.into(),
        ..Banner::default()
    };
    // An empty banner file; the test names /dev/null only to read it.
    let null = drawn(&with(Path::new("/dev/null"), ""), &host).await;
    assert_eq!(null.text, "\n");
    let fifo = host.path("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    assert_eq!(drawn(&with(&fifo, ""), &host).await.text, "\n");
    let latin1 = host.path("latin1");
    std::fs::write(&latin1, b"caf\xe9\n").unwrap();
    assert_eq!(
        drawn(&with(&latin1, ""), &host).await.text,
        "caf\u{fffd}\n\n"
    );
    let passed = read_file(&with(&latin1, "-f inv")).unwrap().unwrap();
    assert_eq!(passed, b"caf\xe9\n");
    // toilet reads the byte as Latin-1: U+00E9 drawn.
    let through = drawn(&with(&latin1, "-f term"), &host).await;
    assert_eq!(through.text, "caf\u{e9}\n\n");
}

#[test]
fn the_type_is_checked_only_when_the_title_is_drawn() {
    let host = Host::new();
    for kind in ["peek", "none", "", "xes", "ada-box"] {
        assert!(check(&titled(kind), &host.tools).is_ok(), "{kind}");
    }
    let err = check(&titled("nope"), &host.tools).unwrap_err();
    assert_eq!(
        err,
        Error::InvalidType {
            kind: "nope".into()
        }
    );
    let untitled = Banner {
        title: String::new(),
        ..titled("nope")
    };
    std::assert_matches!(check(&untitled, &host.tools), Ok(()));
    let from_file = Banner {
        file: "x".into(),
        ..titled("nope")
    };
    std::assert_matches!(check(&from_file, &host.tools), Ok(()));
}

#[test]
fn a_given_font_must_be_term_or_a_font_file() {
    let host = Host::new();
    std::fs::write(host.tools.fonts.cwd.join("local.flf"), "").unwrap();
    let font = |name: &str, given: bool| Banner {
        font: name.into(),
        font_given: given,
        ..titled("peek")
    };
    // `dir.flf` is a directory: `stat` finds it, so sb-go takes it.
    for name in ["term", "big", "mono9", "local", "dir"] {
        assert!(check(&font(name, true), &host.tools).is_ok(), "{name}");
    }
    // Not given, or empty: not checked, as in sb-go.
    std::assert_matches!(check(&font("nope", false), &host.tools), Ok(()));
    std::assert_matches!(check(&font("", true), &host.tools), Ok(()));
    for name in ["nope", "notes"] {
        assert_eq!(
            check(&font(name, true), &host.tools).unwrap_err(),
            Error::InvalidFont {
                font: name.into(),
                fonts: vec!["big".into(), "inv".into(), "mono9".into(), "term".into()],
            },
            "{name}"
        );
    }
    let absolute = host.tools.fonts.cwd.join("local").display().to_string();
    std::assert_matches!(check(&font(&absolute, true), &host.tools), Ok(()));
}

#[test]
fn an_unreadable_font_directory_lists_term_alone() {
    assert_eq!(fonts(Path::new("/nonexistent/figlet")), ["term"]);
}

/// sb-go's error texts and columns (`cmd/motd.go:166-206`): the
/// message, then the list.
#[test]
fn the_errors_read_as_sb_gos() {
    let err = Error::InvalidType {
        kind: "nope".into(),
    };
    assert_eq!(err.to_string(), "invalid banner type specified: nope");
    let listing = err.listing().unwrap();
    let mut lines = listing.lines();
    assert_eq!(lines.next(), Some("Available types:"));
    assert_eq!(lines.next(), Some(""));
    let first = format!(
        "  {:<16}  {:<16}  {:<16}  {:<16}",
        "ada-box", "ada-cmt", "bear", "boxquote"
    );
    assert_eq!(lines.next(), Some(first.as_str()));
    assert_eq!(listing.lines().count(), 2 + 15);
    assert!(
        listing.ends_with(&format!("  {:<16}\n", "xes")),
        "{listing:?}"
    );
    let err = Error::InvalidFont {
        font: "nope".into(),
        fonts: vec!["big".into(), "term".into()],
    };
    assert_eq!(err.to_string(), "invalid font specified: nope");
    assert_eq!(
        err.listing().unwrap(),
        format!(
            "Available fonts (from /usr/share/figlet):\n\n  {:<16}  {:<16}\n",
            "big", "term"
        )
    );
    assert_eq!(Error::NothingSelected.listing(), None);
    let unread = Error::BannerFile {
        path: "p".into(),
        cause: "c".into(),
    };
    assert_eq!(unread.listing(), None);
}

#[test]
fn columns_break_before_every_fourth() {
    assert_eq!(columns::<&str>(&[]), "\n");
    let five = columns(&["a", "b", "c", "d", "e"]);
    assert_eq!(five.lines().count(), 3);
    assert!(five.starts_with("\n  a "));
    assert!(five.contains("d               \n  e "));
}

/// A change detector (kept as one, the maintainer, 2026-11-26): the
/// system's font directory and boxes' global config, as the programs
/// name them; the tests above use temporary directories, so only this
/// sees a name move. It reads nothing.
#[test]
fn the_system_tools_are_the_programs() {
    let tools = Tools::system();
    assert_eq!(tools.fonts.dir, Path::new("/usr/share/figlet")); // a name, not read
    assert_eq!(
        tools.boxes.global_file,
        Path::new("/etc/boxes/boxes-config") // a name, not read
    );
    assert_eq!(TYPES.len(), 59);
}
