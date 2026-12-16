//! The banner (motd spec, Command flow steps 3 and 5; decisions 22, 25
//! and 30): `toilet -f <font> <title>` framed by `boxes -d <type> -a hc -p
//! h8`, or a banner file printed raw or through `toilet <args>`, drawn in
//! process by sb's ports (sb-toilet, sb-boxes; ADR-035) on cli-core's
//! blocking pool, with sb-go's fallbacks and texts (`motd/banner.go`,
//! `cmd/motd.go:162-232`) where the files a program would read aren't
//! there (Difference 44's wording).

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sb_toilet::FontPaths;

use crate::Error;
use crate::packages::CHILD_TIMEOUT;

/// sb-go's 59 boxes designs (`AvailableBannerTypes`, `motd/banner.go:18-25`),
/// in its order, which its error lists.
pub(crate) const TYPES: [&str; 59] = [
    "ada-box",
    "ada-cmt",
    "bear",
    "boxquote",
    "boy",
    "c",
    "c-cmt",
    "c-cmt2",
    "caml",
    "capgirl",
    "cat",
    "cc",
    "columns",
    "diamonds",
    "dog",
    "f90-box",
    "f90-cmt",
    "face",
    "fence",
    "girl",
    "headline",
    "html",
    "html-cmt",
    "ian_jones",
    "important",
    "important2",
    "important3",
    "java-cmt",
    "javadoc",
    "jstone",
    "lisp-cmt",
    "mouse",
    "normand",
    "nuke",
    "parchment",
    "peek",
    "pound-cmt",
    "right",
    "santa",
    "scroll",
    "scroll-akn",
    "shell",
    "simple",
    "spring",
    "stark1",
    "stark2",
    "stone",
    "sunset",
    "tex-box",
    "tex-cmt",
    "twisted",
    "underline",
    "unicornsay",
    "unicornthink",
    "vim-box",
    "vim-cmt",
    "weave",
    "whirly",
    "xes",
];

/// The font toilet always has, with no file (sb-go's `IsValidFont`).
const BUILT_IN_FONT: &str = "term";

/// The font files' extensions: figlet's and toilet's.
const FONT_EXTENSIONS: [&str; 2] = [".flf", ".tlf"];

/// What the banner flags ask for. The default draws none (an empty
/// title); sb's flags give sb-go's defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Banner {
    /// `--title`: no banner when empty and there is no file.
    pub title: String,
    /// `--type`: a boxes design, or `none` (or empty) for no box.
    pub kind: String,
    /// `--font`.
    pub font: String,
    /// Whether `--font` was given: only then is it checked (sb-go's
    /// `bannerFontExplicit`).
    pub font_given: bool,
    /// `--banner-file`: printed instead of the title when set.
    pub file: String,
    /// `--banner-file-toilet`: toilet's arguments for the file, split
    /// with shlex.
    pub file_toilet: String,
}

impl Banner {
    /// Whether the title is drawn: no banner file and a title (sb-go's
    /// `shouldRenderBanner`). The type and font are checked only then.
    fn draws_title(&self) -> bool {
        self.file.is_empty() && !self.title.is_empty()
    }

    /// Whether the title goes through boxes.
    fn boxed(&self) -> bool {
        !self.kind.is_empty() && self.kind != "none"
    }
}

/// Where the ports read their files: toilet's font directory and working
/// directory, and boxes' config lookup; the tests point them at temporary
/// directories.
#[derive(Clone, Debug)]
pub struct Tools {
    /// toilet's `FONTDIR` (the font error lists it) and the directory its
    /// `./<font>` is read from.
    pub fonts: FontPaths,
    /// Where boxes looks for its config.
    pub boxes: sb_boxes::Lookup,
}

impl Tools {
    /// `/usr/share/figlet` and the working directory, and boxes' lookup
    /// from the process's environment, as the programs read them.
    #[must_use]
    pub fn system() -> Self {
        Self {
            fonts: FontPaths {
                dir: PathBuf::from("/usr/share/figlet"),
                // An unreadable working directory: relative paths stay
                // relative to the process's, as before.
                cwd: std::env::current_dir().unwrap_or_default(),
            },
            boxes: sb_boxes::Lookup::from_env(),
        }
    }
}

/// The banner drawn, with what went wrong on the way (sb-go's stderr
/// lines, without their `Warning: ` prefix).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Drawn {
    /// The banner with the line break sb-go's `fmt.Println` adds, or
    /// empty when there is none.
    pub text: String,
    pub warnings: Vec<String>,
}

/// The type and font checks (motd spec, Command flow step 3), run only
/// when the title is drawn: the type is a boxes design or `none`, and a
/// font given is `term` or a font file in `tools.fonts` or the working
/// directory.
///
/// # Errors
///
/// [`Error::InvalidType`] or [`Error::InvalidFont`], with sb-go's lists.
pub(crate) fn check(banner: &Banner, tools: &Tools) -> Result<(), Error> {
    if !banner.draws_title() {
        return Ok(());
    }
    if banner.boxed() && !TYPES.contains(&banner.kind.as_str()) {
        return Err(Error::InvalidType {
            kind: banner.kind.clone(),
        });
    }
    if banner.font_given && !banner.font.is_empty() && !font_exists(&banner.font, tools) {
        return Err(Error::InvalidFont {
            font: banner.font.clone(),
            fonts: fonts(&tools.fonts.dir),
        });
    }
    Ok(())
}

/// sb-go's `IsValidFont`: `term`, or `<font>.flf`/`.tlf` that `stat`
/// finds in the font directory (joined as text, as Go's `filepath.Join`
/// keeps an absolute font under it) or in the working directory.
fn font_exists(font: &str, tools: &Tools) -> bool {
    if font == BUILT_IN_FONT {
        return true;
    }
    FONT_EXTENSIONS.iter().any(|ext| {
        let mut path = OsString::from(tools.fonts.dir.as_os_str());
        path.push("/");
        path.push(font);
        path.push(ext);
        Path::new(&path).exists()
    }) || FONT_EXTENSIONS
        .iter()
        .any(|ext| tools.fonts.cwd.join(format!("{font}{ext}")).exists())
}

/// The fonts the font error lists: `term` and every `.flf` and `.tlf`
/// file's name in `dir` without its extension, once each, sorted
/// (Difference 15; sb-go's map order varied). An unreadable directory
/// lists `term` alone, as in sb-go.
fn fonts(dir: &Path) -> Vec<String> {
    let mut fonts = vec![BUILT_IN_FONT.to_string()];
    if let Ok(entries) = std::fs::read_dir(dir) {
        fonts.extend(entries.flatten().filter_map(|entry| {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            FONT_EXTENSIONS
                .iter()
                .find_map(|ext| name.strip_suffix(ext))
                .map(ToString::to_string)
        }));
    }
    fonts.sort_unstable();
    fonts.dedup();
    fonts
}

/// sb-go's columns for the type and font lists: four to a line, each
/// name after two spaces and padded to 16, a line break before every
/// fourth and one at the end. Why not `uutils_term_grid` (in the tree for
/// `sb list`): it fits columns to a width, with no fixed count, and keeps
/// neither sb-go's leading line break nor its trailing padding.
pub(crate) fn columns<S: AsRef<str>>(names: &[S]) -> String {
    let mut text = String::new();
    for (index, name) in names.iter().enumerate() {
        if index % 4 == 0 {
            text.push('\n');
        }
        let _ = write!(text, "  {:<16}", name.as_ref());
    }
    text.push('\n');
    text
}

/// The banner file's bytes, read before collection starts so that an
/// unreadable one stops the run (exit 1): `None` without `--banner-file`.
/// Any file reads as in sb-go's `os.ReadFile` (`/dev/null` is an empty
/// banner, art in any encoding passes), but opened without blocking, as
/// cli-core opens Saltbox's files (`config::read_flags`: a FIFO with no
/// writer reads as empty and can't hang the login), and up to cli-core's
/// 1 MiB (Difference 29). Why not cli-core's `read_small`: it takes only a
/// regular file in UTF-8, and sb-go printed `/dev/null` and Latin-1 art.
///
/// # Errors
///
/// [`Error::BannerFile`] with sb-go's text when it can't be read.
pub(crate) fn read_file(banner: &Banner) -> Result<Option<Vec<u8>>, Error> {
    use rustix::fs::{Mode, OFlags};
    use std::io::Read as _;
    if banner.file.is_empty() {
        return Ok(None);
    }
    let unread = |cause: String| Error::BannerFile {
        path: banner.file.clone(),
        cause,
    };
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = rustix::fs::open(banner.file.as_str(), flags, Mode::empty())
        .map(std::fs::File::from)
        .map_err(|errno| unread(std::io::Error::from(errno).to_string()))?;
    let cap = sb_cli_core::config::MAX_FILE_BYTES;
    let mut bytes = Vec::new();
    file.take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| unread(err.to_string()))?;
    if bytes.len() > cap {
        return Err(unread("larger than 1 MiB".to_string()));
    }
    Ok(Some(bytes))
}

/// The banner (Command flow step 5): the file's text raw, or through
/// toilet with `--banner-file-toilet`'s arguments; else the title through
/// toilet, then boxes unless the type is `none`; nothing without a title.
/// Drawn on cli-core's blocking pool, beside collection (decision 25);
/// `colour` is whether stdout takes colour, which decides whether boxes
/// keeps escape sequences (Difference 41).
pub(crate) async fn draw(
    banner: &Banner,
    file: Option<Vec<u8>>,
    tools: &Tools,
    colour: bool,
) -> Drawn {
    let (banner, tools) = (banner.clone(), tools.clone());
    let title = banner.title.clone();
    let task = sb_cli_core::spawn::blocking(move || draw_now(&banner, file, &tools, colour));
    let failed = |why: &str| Drawn {
        text: fallback(&title) + "\n",
        warnings: vec![format!("Error creating banner: {why}")],
    };
    // The ports' limits bound the work; the children's 5 s stays as a
    // backstop, so a banner can never hold up a login. A drawing still
    // running is left behind: sb ends its runtime without waiting for
    // blocking tasks (`shutdown_background`).
    match tokio::time::timeout(CHILD_TIMEOUT, task).await {
        Ok(Ok(drawn)) => drawn,
        Ok(Err(err)) => {
            // A panic's message goes to the run log only, as a section's
            // does (motd decision 12).
            tracing::warn!(error = %err, "the banner's drawing failed");
            failed("the drawing failed")
        }
        Err(_) => {
            tracing::warn!("the banner's drawing passed 5 s");
            failed("timed out after 5s")
        }
    }
}

/// [`draw`]'s work.
fn draw_now(banner: &Banner, file: Option<Vec<u8>>, tools: &Tools, colour: bool) -> Drawn {
    let mut warnings = Vec::new();
    let text = match file {
        // Bytes that aren't UTF-8 show as U+FFFD (Difference 29).
        Some(content) if banner.file_toilet.is_empty() => {
            String::from_utf8_lossy(&content).into_owned()
        }
        Some(content) => from_file(&content, &banner.file_toilet, tools, &mut warnings),
        None if banner.title.is_empty() => return Drawn::default(),
        None => title(banner, tools, colour, &mut warnings),
    };
    for warning in &warnings {
        tracing::warn!(warning = %warning, "motd banner warning");
    }
    Drawn {
        text: text + "\n",
        warnings,
    }
}

/// sb-go's fallback banner.
fn fallback(title: &str) -> String {
    format!("--- {title} ---\n")
}

/// The command as sb-exec showed it in a failure: the program and its
/// arguments joined by spaces, unquoted (`Cmd::shown`).
fn shown(program: &str, args: &[String]) -> String {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

/// toilet's output and stderr together, as the failing child's were.
fn output(failure: &sb_toilet::Failure) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(failure.stdout()),
        failure.stderr()
    )
}

/// sb-go's `GenerateBanner`: toilet's title, boxed unless the type is
/// `none`. The title goes after `--`, so one that starts with `-` is
/// drawn rather than read as an option (Difference 45); a failure still
/// names the command as sb-go ran it, without the `--`.
fn title(banner: &Banner, tools: &Tools, colour: bool, warnings: &mut Vec<String>) -> String {
    let run = ["-f", banner.font.as_str(), "--", banner.title.as_str()];
    let drawn = match sb_toilet::run(&run, b"", &tools.fonts) {
        Ok(out) => String::from_utf8_lossy(&out).into_owned(),
        Err(failure) => {
            tracing::info!(detail = %failure.detail(), "toilet's port didn't draw the title");
            if let Some(dir) = failure.missing_dir() {
                warnings.push(format!(
                    "no fonts in {}, using fallback banner",
                    dir.display()
                ));
            } else {
                let args = ["-f".to_owned(), banner.font.clone(), banner.title.clone()];
                let message = format!(
                    "{} exited with code {}",
                    shown("toilet", &args),
                    failure.code()
                );
                if banner.boxed() {
                    warnings.push(format!("Error running toilet: {message}"));
                } else {
                    warnings.push(format!("Error creating banner: {message}"));
                    warnings.push(format!("Command output: {}", output(&failure)));
                }
            }
            return fallback(&banner.title);
        }
    };
    if !banner.boxed() {
        return drawn;
    }
    let draw = sb_boxes::Draw { padding: 8, colour };
    match sb_boxes::draw(&banner.kind, drawn.as_bytes(), draw, &tools.boxes) {
        Ok(boxed) => {
            for note in &boxed.notes {
                tracing::info!(note = %note, "boxes' port noted");
            }
            boxed.text
        }
        Err(sb_boxes::Error::NoConfig) => {
            warnings.push("no boxes config file found, using toilet only".to_owned());
            drawn
        }
        Err(sb_boxes::Error::Failed {
            code,
            stderr,
            detail,
        }) => {
            tracing::info!(detail = %detail, "boxes' port didn't draw the box");
            warnings.push(format!(
                "Error running boxes: boxes -d {} -a hc -p h8 exited with code {code}",
                banner.kind
            ));
            if !stderr.is_empty() {
                warnings.push(format!("Boxes stderr: {stderr}"));
            }
            fallback(&banner.title)
        }
    }
}

/// sb-go's `GenerateBannerFromFile`: the file's text through toilet with
/// `args` split by shlex (decision 22,
/// <https://docs.rs/shlex/2.0.1/shlex/fn.split.html>: POSIX shell words,
/// `None` for an unterminated quote or escape); the text unchanged when
/// that fails. Why not sb-go's own splitter: the stack table names shlex,
/// and the two agree on every form toilet's options take (Difference 30).
fn from_file(content: &[u8], args: &str, tools: &Tools, warnings: &mut Vec<String>) -> String {
    let text = String::from_utf8_lossy(content).into_owned();
    let Some(args) = shlex::split(args) else {
        warnings.push(
            "Error parsing banner-file-toilet args: unterminated escape or quote".to_string(),
        );
        return text;
    };
    match sb_toilet::run(&args, content, &tools.fonts) {
        Ok(out) => String::from_utf8_lossy(&out).into_owned(),
        Err(failure) => {
            tracing::info!(detail = %failure.detail(), "toilet's port didn't draw the banner file");
            if let Some(dir) = failure.missing_dir() {
                warnings.push(format!(
                    "no fonts in {}, cannot process banner file",
                    dir.display()
                ));
            } else {
                let message = format!(
                    "{} exited with code {}",
                    shown("toilet", &args),
                    failure.code()
                );
                warnings.push(format!("Error creating banner from file: {message}"));
                warnings.push(format!("Command output: {}", output(&failure)));
            }
            text
        }
    }
}

#[cfg(test)]
mod tests {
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
            format!(
                "could not read banner file '{missing}': No such file or directory (os error 2)"
            )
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
}
