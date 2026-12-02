//! sb's port of toilet 0.3 (Copyright Sam Hocevar, WTFPL-2), with
//! Debian's `add-center-option.patch` (Kirill Rekhov, WTFPL-2), and of
//! the parts of libcaca 0.99.beta20 it draws with: `toilet <args>` without
//! a child process, the same bytes on stdout, or the same failure (toilet
//! spec; ADR-035).
//!
//! The crate reads the font files it is asked for and nothing else: no
//! environment, no process, no thread.

mod args;
mod caca;
mod render;

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use args::{Opt, atoi};
use caca::figfont::{FigFont, HMode};
use caca::{Canvas, file};
use render::{Context, EXPORTS, Export, FILTERS, Filter, Font, Term};

/// Where toilet looks for a font: its `FONTDIR`, which `-d` replaces, and
/// the working directory its `./<font>` and any relative path are joined
/// to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontPaths {
    /// toilet's `FONTDIR`: `/usr/share/figlet`.
    pub dir: PathBuf,
    /// The directory relative paths are read from.
    pub cwd: PathBuf,
}

impl FontPaths {
    /// `/usr/share/figlet` and the process's working directory.
    ///
    /// # Errors
    ///
    /// The working directory can't be read.
    pub fn system() -> std::io::Result<Self> {
        Ok(Self {
            dir: PathBuf::from("/usr/share/figlet"),
            cwd: std::env::current_dir()?,
        })
    }
}

/// How toilet would have ended: its exit code, what it had written to
/// stdout and stderr, and why, for the run log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("toilet exited with code {code}")]
pub struct Failure {
    code: u8,
    stdout: Vec<u8>,
    stderr: String,
    fonts_missing: Option<PathBuf>,
    detail: String,
}

impl Failure {
    fn new(code: u8, stdout: Vec<u8>, stderr: String) -> Self {
        let detail = stderr.trim_end().to_owned();
        Self {
            code,
            stdout,
            stderr,
            fonts_missing: None,
            detail,
        }
    }

    /// toilet's exit code: 255 for its `return -1`, 1 for getopt's errors.
    #[must_use]
    pub fn code(&self) -> u8 {
        self.code
    }

    /// What toilet had written to stdout.
    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    /// What toilet wrote to stderr, byte for byte.
    #[must_use]
    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// The font didn't load and the directory it was looked for in isn't
    /// there at all: what motd reads as "the files aren't there".
    #[must_use]
    pub fn fonts_missing(&self) -> bool {
        self.fonts_missing.is_some()
    }

    /// The font directory that isn't there, when [`Failure::fonts_missing`].
    #[must_use]
    pub fn missing_dir(&self) -> Option<&Path> {
        self.fonts_missing.as_deref()
    }

    /// The cause, for the run log: each file tried and why it didn't load.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// C's `isspace` in the C locale: the ASCII white space and the vertical
/// tab, which `u8::is_ascii_whitespace` leaves out (`atoi`, `sscanf`).
pub(crate) fn c_isspace(c: u8) -> bool {
    c.is_ascii_whitespace() || c == 0x0b
}

/// The error for a canvas or output past sb's limits.
fn too_large(out: Vec<u8>) -> Failure {
    Failure::new(255, out, "error: banner too large\n".to_owned())
}

/// What `toilet <args>` prints on stdout, with `stdin` as its input;
/// stdin is read only when `args` hold no message word, as toilet reads it.
///
/// # Errors
///
/// [`Failure`] where toilet ends with a non-zero exit code.
pub fn run<A: AsRef<OsStr>>(
    args: &[A],
    stdin: &[u8],
    fonts: &FontPaths,
) -> Result<Vec<u8>, Failure> {
    let args: Vec<Vec<u8>> = args
        .iter()
        .map(|a| a.as_ref().as_bytes().to_vec())
        .collect();
    let parsed = args::parse(&args);
    let mut font: Vec<u8> = b"ascii9".to_vec();
    let mut dir: Vec<u8> = fonts.dir.as_os_str().as_bytes().to_vec();
    let mut term_width: u32 = 80;
    let mut hmode = HMode::Default;
    let mut filters: Vec<Filter> = Vec::new();
    let mut export = Export::Utf8;
    let mut infocode = -1;
    for opt in parsed.opts {
        match opt {
            Opt::Help => return Ok(format!("{HELP}{USAGE}").into_bytes()),
            Opt::Infocode(a) => infocode = atoi(&a),
            Opt::Version => return Ok(version().into_bytes()),
            Opt::Font(a) => font = a,
            Opt::Directory(a) => dir = a,
            Opt::Filter(a) if a == b"list" => return Ok(filter_list().into_bytes()),
            Opt::Filter(a) => {
                if let Err(rest) = render::parse_filters(&a, &mut filters) {
                    let rest = String::from_utf8_lossy(&rest);
                    return Err(Failure::new(
                        255,
                        Vec::new(),
                        format!("unknown filter near `{rest}'\n"),
                    ));
                }
            }
            Opt::Gay => filters.push(Filter::Gay),
            Opt::Metal => filters.push(Filter::Metal),
            // `atoi` into toilet's `unsigned int`.
            Opt::Width(a) => term_width = u32::from_le_bytes(atoi(&a).to_le_bytes()),
            // -t asks fds 1, 2 and 0 for a terminal's width; under sb they
            // are never a terminal (toilet spec, "Decisions", 5). Debian's -c
            // asks fd 1 the same, then adds the filter.
            Opt::TermWidth => {}
            Opt::Center => filters.push(Filter::Center),
            Opt::Mode(m) => hmode = HMode::from_name(m),
            Opt::Export(a) if a == b"list" => return Ok(export_list().into_bytes()),
            Opt::Export(a) => match EXPORTS.iter().find(|(name, _, _)| name.as_bytes() == a) {
                Some(&(_, format, _)) => export = format,
                None => return Err(unknown_export(&a)),
            },
            // toilet ignored export_set's answer for these two; sb
            // refuses them as any other export (toilet spec, "Decisions", 4).
            Opt::Irc => return Err(unknown_export(b"irc")),
            Opt::Html => return Err(unknown_export(b"html")),
        }
    }
    if let Some(error) = parsed.error {
        return Err(Failure::new(
            1,
            b"Try `toilet --help' for more information.\n".to_vec(),
            format!("{error}\n"),
        ));
    }
    match infocode {
        -1 => {}
        0 => return Ok(version().into_bytes()),
        1 => return Ok(b"20201\n".to_vec()),
        2 => return Ok([dir.as_slice(), b"\n"].concat()),
        3 => return Ok([font.as_slice(), b"\n"].concat()),
        4 => return Ok(format!("{term_width}\n").into_bytes()),
        _ => return Ok(Vec::new()),
    }

    let font_driver = if font.eq_ignore_ascii_case(b"term") {
        Font::Term(Term::new())
    } else {
        // toilet's `int` width for libcaca.
        let width = i32::from_le_bytes(term_width.to_le_bytes());
        Font::Fig(Box::new(load_font(&dir, &font, hmode, width, fonts)?))
    };
    let mut cx = Context {
        font: font_driver,
        cv: Canvas::new(0, 0).map_err(|_| too_large(Vec::new()))?,
        term_width,
        filters,
        export,
        out: Vec::new(),
    };
    let rendered = if parsed.words.is_empty() {
        cx.render_stdin(stdin)
    } else {
        cx.render_list(&parsed.words)
    };
    if rendered.is_ok() {
        return Ok(cx.out);
    }
    let mut out = cx.out;
    out.truncate(render::MAX_OUTPUT);
    Err(too_large(out))
}

fn unknown_export(format: &[u8]) -> Failure {
    let format = String::from_utf8_lossy(format);
    Failure::new(
        255,
        Vec::new(),
        format!("unknown export format `{format}'\n"),
    )
}

/// `path` as the process would open it: a relative one from `cwd`
/// (`Path::join` keeps an absolute one as it is).
fn resolve(path: &Path, cwd: &Path) -> PathBuf {
    cwd.join(path)
}

/// `init_figlet`: `<dir>/<font>`, then `./<font>`, each through
/// `open_charfont`'s `.tlf` and `.flf` tries; the first file that opens is
/// parsed, and a parse failure moves on to the next base.
fn load_font(
    dir: &[u8],
    font: &[u8],
    hmode: HMode,
    width: i32,
    fonts: &FontPaths,
) -> Result<FigFont, Failure> {
    let mut why = Vec::new();
    let bases = [
        [dir, b"/", font].concat(),
        [b"./".as_slice(), font].concat(),
    ];
    for base in &bases {
        let candidates = [
            base.clone(),
            [base.as_slice(), b".tlf"].concat(),
            [base.as_slice(), b".flf"].concat(),
        ];
        let opened = candidates.iter().find_map(|candidate| {
            let path = resolve(Path::new(OsStr::from_bytes(candidate)), &fonts.cwd);
            file::open(&path).map(|o| (path, o))
        });
        let Some((path, opened)) = opened else {
            why.push(format!("{}: not found", String::from_utf8_lossy(base)));
            continue;
        };
        match opened {
            file::Opened::Unreadable(reason) => why.push(reason),
            file::Opened::Lines(lines) => match FigFont::load(lines, hmode, width) {
                Ok(Ok(f)) => return Ok(f),
                Ok(Err(reason)) => why.push(format!("{}: {reason}", path.display())),
                Err(_) => why.push(format!("{}: past sb's limits", path.display())),
            },
        }
    }
    let font_name = String::from_utf8_lossy(font);
    let mut failure = Failure::new(
        255,
        Vec::new(),
        format!("error: could not load font {font_name}\n"),
    );
    let dir_path = resolve(Path::new(OsStr::from_bytes(dir)), &fonts.cwd);
    failure.fonts_missing = (!dir_path.exists()).then_some(dir_path);
    failure.detail = format!("could not load font {font_name}: {}", why.join("; "));
    Err(failure)
}

/// toilet 0.3's `USAGE`, with Debian's `c`.
const USAGE: &str = "Usage: toilet [ -hkosctvSW ] [ -d fontdirectory ]\n              [ -f fontfile ] [ -F filter ] [ -w outputwidth ]\n              [ -I infocode ] [ -E format ] [ message ]\n";

/// toilet 0.3's `HELP`, with Debian's `-c` line.
const HELP: &str = "  -f, --font <name>        select the font
  -d, --directory <dir>    specify font directory
  -s, -S, -k, -W, -o       render mode (default, force smushing,
                           kerning, full width, overlap)
  -w, --width <width>      set output width
  -t, --termwidth          adapt to terminal's width
  -c, --center             center text horizontally within terminal width
  -F, --filter <filters>   apply one or several filters to the text
  -F, --filter list        list available filters
      --gay                rainbow filter (same as -F gay)
      --metal              metal filter (same as -F metal)
  -E, --export <format>    select export format
  -E, --export list        list available export formats
      --irc                output IRC colour codes (same as -E irc)
      --html               output an HTML document (same as -E html)
  -h, --help               display this help and exit
  -I, --infocode <code>    print FIGlet-compatible infocode
  -v, --version            output version information and exit
";

/// `version()`, with the empty date Ubuntu's build has.
fn version() -> String {
    format!(
        "TOIlet Copyright 2006 Sam Hocevar\nInternet: <sam@hocevar.net> Version: 0.3, date:   \n\nTOIlet, along with the various TOIlet fonts and documentation, may be\nfreely copied and distributed.\n\nIf you use TOIlet, please send an e-mail message to <sam@hocevar.net>.\n\nThe latest version of TOIlet is available from the web site,\n        http://libcaca.zoy.org/toilet.html\n\n{USAGE}"
    )
}

/// `filter_list`.
fn filter_list() -> String {
    let mut text = String::from("Available filters:\n");
    for (name, _, description) in FILTERS {
        if let Some(description) = description {
            let _ = writeln!(text, "\"{name}\": {description}");
        }
    }
    text
}

/// `export_list`, of the formats sb keeps.
fn export_list() -> String {
    let mut text = String::from("Available export formats:\n");
    for (name, _, description) in EXPORTS {
        let _ = writeln!(text, "\"{name}\": {description}");
    }
    text
}

/// For the tests: an `OsString` from bytes.
#[cfg(test)]
fn os(bytes: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt as _;
    std::ffi::OsString::from_vec(bytes.to_vec())
}

#[cfg(test)]
mod tests {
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
}
