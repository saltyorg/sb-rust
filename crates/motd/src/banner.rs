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
mod tests;
