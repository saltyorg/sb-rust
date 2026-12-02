//! sb's port of the drawing half of boxes 2.3.2 (Copyright (c) 1999-2026
//! Thomas Jensen and the boxes contributors, GPL-3.0-only): `boxes -d
//! <design> -a hc -p h<n>` without a child process, from the boxes config
//! boxes would find, with boxes' output, messages and exit codes (boxes
//! spec; ADR-035).
//!
//! The crate reads the config files it finds and nothing else; it reads
//! no environment except in [`Lookup::from_env`], starts no process and
//! spawns no thread.

mod discovery;
mod generate;
mod input;
mod lexer;
mod parser;
mod rules;
mod text;

use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use discovery::{NotFound, Unread};
use input::Fault;
use parser::{Design, Files};

/// Where boxes looks for its config: the environment it reads, and the
/// global locations (Debian's `GLOBALCONF` first). The tests point all of
/// them at temporary directories.
#[derive(Clone, Debug)]
pub struct Lookup {
    /// `$BOXES`.
    pub boxes: Option<PathBuf>,
    /// `$HOME`.
    pub home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`.
    pub xdg_config_home: Option<PathBuf>,
    /// `/etc/boxes/boxes-config`.
    pub global_file: PathBuf,
    /// `/etc/xdg/boxes`, `/usr/local/share/boxes`, `/usr/share/boxes`.
    pub global_dirs: Vec<PathBuf>,
}

impl Lookup {
    /// The process's `BOXES`, `HOME` and `XDG_CONFIG_HOME`, and Ubuntu's
    /// global locations.
    #[must_use]
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        Self {
            boxes: var("BOXES"),
            home: var("HOME"),
            xdg_config_home: var("XDG_CONFIG_HOME"),
            global_file: PathBuf::from("/etc/boxes/boxes-config"),
            global_dirs: [
                "/etc/xdg/boxes",
                "/usr/local/share/boxes",
                "/usr/share/boxes",
            ]
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        }
    }
}

/// How to draw: `-a hc` always; `-p h<padding>`; and whether escape
/// sequences in the text are kept (boxes' `--color`) or taken out
/// (`--no-color`).
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    /// The columns left and right of the text (`-p h<padding>`).
    pub padding: u16,
    /// Keep the text's escape sequences.
    pub colour: bool,
}

/// The text in the box, and the messages boxes would have printed on
/// stderr while still succeeding (a parent config that isn't there, a
/// design skipped for a syntax error), for the run log.
#[derive(Debug)]
pub struct Drawn {
    /// What boxes writes on stdout.
    pub text: String,
    /// boxes' stderr lines, each without its newline.
    pub notes: Vec<String>,
}

/// How `boxes` would have failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No config file found: what motd reads as "the files aren't there".
    #[error("boxes: Can't find config file.")]
    NoConfig,
    /// boxes' stderr, byte for byte, and its exit code.
    #[error("{stderr}")]
    Failed {
        /// boxes' exit code.
        code: u8,
        /// What boxes wrote on stderr.
        stderr: String,
        /// The cause and the config files read, for the run log.
        detail: String,
    },
}

/// sb's limit on the text (boxes spec, "Limits"): motd gives toilet's
/// output, itself capped at 1 MiB.
const MAX_TEXT: usize = 1024 * 1024;
/// sb's limit on the config files of a run: the first and its parents.
pub(crate) const MAX_FILES: usize = 16;
/// sb's limit on the messages kept (boxes spec, "Limits"), as sb-exec
/// kept a child's output: past it, one line says how many more there
/// were, and the last is kept.
const MAX_MESSAGES: usize = 1024 * 1024;

/// boxes' stderr as it goes: `yyerror`'s lines and the others.
#[derive(Debug)]
pub(crate) struct Messages {
    /// The config file being read, as boxes shows it.
    file: String,
    colour: bool,
    lines: Vec<Vec<u8>>,
    /// The bytes of `lines`, newlines counted.
    bytes: usize,
    /// The lines past [`MAX_MESSAGES`], and the last of them.
    dropped: usize,
    last: Option<Vec<u8>>,
}

impl Messages {
    pub(crate) fn new(file: String, colour: bool) -> Self {
        Self {
            file,
            colour,
            lines: Vec::new(),
            bytes: 0,
            dropped: 0,
            last: None,
        }
    }

    /// One line, kept while the lines fit in [`MAX_MESSAGES`].
    fn push(&mut self, line: Vec<u8>) {
        if self.dropped == 0 && self.bytes + line.len() < MAX_MESSAGES {
            self.bytes += line.len() + 1;
            self.lines.push(line);
        } else {
            self.dropped += 1;
            self.last = Some(line);
        }
    }

    pub(crate) fn file(&self) -> &str {
        &self.file
    }

    pub(crate) fn set_file(&mut self, file: &str) {
        file.clone_into(&mut self.file);
    }

    /// Whether escape sequences are shown (`color_output_enabled`).
    pub(crate) fn colour(&self) -> bool {
        self.colour
    }

    /// parsing.c: `yyerror`: `boxes: <file>: line <n>: <text>`.
    pub(crate) fn at(&mut self, line: usize, text: &[u8]) {
        let mut out = format!("boxes: {}: line {line}: ", self.file).into_bytes();
        out.extend_from_slice(text);
        self.push(out);
    }

    /// `boxes: <text>`.
    pub(crate) fn plain(&mut self, text: &str) {
        self.push(format!("boxes: {text}").into_bytes());
    }

    /// bxstring.c: a refused character, as `bxs_from_unicode` prints it.
    pub(crate) fn illegal_character(&mut self, c: char) {
        let code = u32::from(c);
        self.plain(&format!(
            "illegal character '{c}' ({code:#010x}) encountered in string"
        ));
    }

    /// The lines, each without its newline.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .lines
            .iter()
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect();
        if self.dropped > 1 {
            lines.push(format!(
                "boxes: {} more messages left out (sb keeps {MAX_MESSAGES} bytes of them)",
                self.dropped - 1
            ));
        }
        lines.extend(
            self.last
                .iter()
                .map(|l| String::from_utf8_lossy(l).into_owned()),
        );
        lines
    }

    /// boxes ends: exit code `code`, with what it wrote and why.
    fn fail(&self, code: u8, files: &[PathBuf]) -> Error {
        let stderr = self.lines().iter().fold(String::new(), |mut s, l| {
            s.push_str(l);
            s.push('\n');
            s
        });
        let last = stderr.trim_end().lines().last().unwrap_or_default();
        Error::Failed {
            code,
            detail: format!(
                "{last} (config files read: {})",
                files
                    .iter()
                    .map(|f| shown(f.as_os_str().as_bytes()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            stderr,
        }
    }
}

/// The lookup's files, as the parser asks for them.
struct Access<'l>(&'l Lookup);

impl Files for Access<'_> {
    fn global(&self, msgs: &mut Messages) -> Option<PathBuf> {
        let found = discovery::global(self.0).map(PathBuf::from);
        if found.is_none() {
            msgs.plain("Can't find config file.");
        }
        found
    }

    fn can_open(&self, path: &Path) -> bool {
        discovery::can_read_file(path.as_os_str())
    }
}

/// A path as boxes shows it: decoded as UTF-8, `?` for what isn't.
fn shown(bytes: &[u8]) -> String {
    lexer::decode(bytes).into_iter().collect()
}

/// One config file read and parsed; `Err` with an exit code where boxes
/// ends there.
fn parse_file(
    path: &Path,
    design: &str,
    found: &[Design],
    lookup: &Lookup,
    msgs: &mut Messages,
) -> Result<parser::Parsed, u8> {
    let aliases: Vec<String> = found.iter().flat_map(|d| d.aliases.clone()).collect();
    // Read by its own name, shown as boxes shows it.
    let file = shown(path.as_os_str().as_bytes());
    let parsed = match discovery::read_config(path) {
        Ok(buf) => parser::parse(&buf, &file, design, &aliases, &Access(lookup), msgs),
        Err(Unread::Unreadable) => {
            msgs.plain(&format!("Couldn't open config file '{file}' for input"));
            parser::Parsed::default()
        }
        Err(Unread::TooLarge) => {
            msgs.plain(&format!("{file}: config file too large"));
            parser::Parsed::default()
        }
    };
    if parsed.jammed {
        msgs.push(b"flex scanner jammed".to_vec());
        return Err(2);
    }
    if parsed.crashed {
        return Err(1);
    }
    Ok(parsed)
}

/// The designs found, and the config files read.
type Found = (Vec<Design>, Vec<PathBuf>);

/// parsing.c: `parse_config_files` for one design: the first file, then
/// its parents and theirs, each once; the first design found is drawn.
/// Gives the designs found and the files read.
fn find_design(
    first: PathBuf,
    design: &str,
    lookup: &Lookup,
    msgs: &mut Messages,
) -> Result<Found, (u8, Vec<PathBuf>)> {
    let mut parents: Vec<PathBuf> = Vec::new();
    // As written: boxes compares the strings, where `Path`'s `==` doesn't.
    let mut known: HashSet<std::ffi::OsString> = HashSet::new();
    let mut read: Vec<PathBuf> = Vec::new();
    let mut found: Vec<Design> = Vec::new();
    // Parents past sb's limit: the files' own extra ones, and the list's.
    let mut skipped = 0;
    let mut next = Some(first);
    while let Some(file) = next.take() {
        let parsed = parse_file(&file, design, &found, lookup, msgs);
        read.push(file);
        let parsed = parsed.map_err(|code| (code, read.clone()))?;
        skipped += parsed.more_parents;
        // record_parent_config_files: each file's parents, last first.
        for parent in parsed.parents.into_iter().rev() {
            if known.insert(parent.clone().into_os_string()) {
                parents.push(parent);
            }
        }
        if let Some(d) = parsed.design
            && !found.iter().any(|f| f.name.eq_ignore_ascii_case(&d.name))
        {
            found.push(d);
        }
        next = parents.get(read.len() - 1).cloned();
        if next.is_some() && read.len() == MAX_FILES {
            skipped += parents.len() - (read.len() - 1);
            next = None;
        }
    }
    if skipped > 0 {
        msgs.plain(&format!(
            "{skipped} parent config files skipped: sb reads at most {MAX_FILES} config files"
        ));
    }
    if found.is_empty() {
        msgs.plain(&format!("unknown box design -- {design}"));
        return Err((1, read));
    }
    Ok((found, read))
}

/// `boxes -d <design> -a hc -p h<padding>` on `text`.
///
/// # Errors
/// [`Error::NoConfig`] when no config file is found anywhere (boxes'
/// `Can't find config file.`), [`Error::Failed`] for every other way
/// boxes ends with a non-zero code.
pub fn draw(design: &str, text: &[u8], draw: Draw, lookup: &Lookup) -> Result<Drawn, Error> {
    let mut msgs = Messages::new(String::new(), draw.colour);
    let first = match discovery::discover(lookup, &mut msgs) {
        Ok(path) => PathBuf::from(path),
        Err(NotFound::Nowhere) => return Err(Error::NoConfig),
        Err(NotFound::FromBoxes) => return Err(msgs.fail(1, &[])),
    };
    let (found, files) = find_design(first, design, lookup, &mut msgs)
        .map_err(|(code, read)| msgs.fail(code, &read))?;
    let chosen = &found[0];
    if text.len() > MAX_TEXT {
        msgs.plain("box too large");
        return Err(msgs.fail(1, &files));
    }
    let analyzed = match input::analyze(text, chosen) {
        Ok(analyzed) => analyzed,
        Err(Fault::Illegal(c)) => {
            msgs.illegal_character(c);
            return Err(msgs.fail(1, &files));
        }
        Err(Fault::TooLarge) => {
            msgs.plain("box too large");
            return Err(msgs.fail(1, &files));
        }
        Err(Fault::Work(line)) => {
            msgs.set_file(&chosen.file);
            msgs.at(line, b"replace rules past sb's work limit");
            return Err(msgs.fail(1, &files));
        }
        Err(Fault::Rule(line, why)) => {
            msgs.set_file(&chosen.file);
            msgs.at(line, why.as_bytes());
            return Err(msgs.fail(1, &files));
        }
    };
    if analyzed.lines.is_empty() {
        return Ok(Drawn {
            text: String::new(),
            notes: msgs.lines(),
        });
    }
    let Ok(text) = generate::draw(chosen, &analyzed, draw.padding, draw.colour) else {
        msgs.plain("box too large");
        return Err(msgs.fail(1, &files));
    };
    Ok(Drawn {
        text,
        notes: msgs.lines(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_env_names_ubuntus_global_locations() {
        let lookup = Lookup::from_env();
        let file = Path::new("/etc/boxes/boxes-config"); // compared, never read
        assert_eq!(lookup.global_file, file);
        let dirs = [
            "/etc/xdg/boxes",         // compared, never read
            "/usr/local/share/boxes", // compared, never read
            "/usr/share/boxes",       // compared, never read
        ];
        assert_eq!(lookup.global_dirs, dirs.map(PathBuf::from));
    }

    #[test]
    fn messages_past_their_limit_keep_a_count_and_the_last() {
        let mut msgs = Messages::new(String::new(), false);
        let long = "x".repeat(MAX_MESSAGES / 2);
        msgs.plain(&long);
        msgs.plain("second");
        assert_eq!(msgs.lines().len(), 2);
        msgs.plain(&long);
        assert_eq!(
            msgs.lines().len(),
            3,
            "one past: kept as the last, no count"
        );
        msgs.plain("third");
        msgs.plain("last");
        let lines = msgs.lines();
        assert_eq!(
            lines[2..],
            [
                format!("boxes: 2 more messages left out (sb keeps {MAX_MESSAGES} bytes of them)"),
                "boxes: last".to_owned()
            ]
        );
    }

    #[test]
    fn a_failure_names_its_cause_and_files() {
        let mut msgs = Messages::new(String::new(), false);
        msgs.plain("first");
        msgs.plain("unknown box design -- x");
        let Error::Failed {
            code,
            stderr,
            detail,
        } = msgs.fail(1, &[PathBuf::from("a.cfg"), PathBuf::from("b.cfg")])
        else {
            panic!("a failure");
        };
        assert_eq!(
            (code, stderr.as_str()),
            (1, "boxes: first\nboxes: unknown box design -- x\n")
        );
        assert_eq!(
            detail,
            "boxes: unknown box design -- x (config files read: a.cfg, b.cfg)"
        );
        assert_eq!(
            Error::NoConfig.to_string(),
            "boxes: Can't find config file."
        );
    }
}
