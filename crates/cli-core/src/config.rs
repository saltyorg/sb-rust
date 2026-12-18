//! sb's own config file and the Saltbox paths it lives under (spec:
//! startup step 6).
//!
//! `<server_appdata_path>/sb/config.toml` (`/opt/sb/config.toml` by
//! default), so Saltbox backups cover it. `server_appdata_path` comes from
//! the Saltbox inventory with sb-go's rules (layout/paths.go
//! `loadServerAppdataPath`), read with saphyr. The file is TOML,
//! read with the `toml` crate through serde, strictly: an unknown key,
//! theme or role is an error, which the caller shows as a warning before
//! using the built-in theme. Both files are readable without root (the
//! config is 0664, the inventory world-readable), so help and version use
//! the theme too.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::theme::{Palette, Profile, Role};

mod appdata;
pub mod yaml;

/// The Saltbox checkout (sb-go's `SaltboxRepoPath`), unless
/// `SB_SALTBOX_DIR` moves it.
const SALTBOX_DIR: &str = "/srv/git/saltbox";

/// The Saltbox root: `SB_SALTBOX_DIR` (tests and debugging, as
/// `SB_CONFIG`; sudo's relaunch drops it) when set and not empty, else
/// `/srv/git/saltbox` (config spec: one root for the inventory and the
/// config files). Why not clap's `Arg::env`: the root is read before the
/// parse (the theme colours help), and it would need a flag.
pub fn saltbox_dir(var: Option<OsString>) -> PathBuf {
    var.filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(SALTBOX_DIR), PathBuf::from)
}

/// The Sandbox checkout: `SB_SANDBOX_DIR`'s value `var` (tests,
/// debugging and CI, as `SB_SALTBOX_DIR`; sudo's relaunch drops it) when
/// set and not empty, else `<appdata>/sandbox`, `appdata` being
/// `server_appdata_path`. The binary reads the variable and passes it
/// in. Why not clap's `Arg::env`: as [`saltbox_dir`], it is read outside
/// the parse and would need a flag.
pub fn sandbox_dir(var: Option<OsString>, appdata: &Path) -> PathBuf {
    var.filter(|value| !value.is_empty())
        .map_or_else(|| appdata.join("sandbox"), PathBuf::from)
}

/// The Sandbox checkout, resolving `appdata` lazily when `var` is unset.
///
/// Behaves identically to [`sandbox_dir`], avoiding reading and parsing
/// the inventory when `SB_SANDBOX_DIR` already names the checkout.
#[must_use]
pub fn sandbox_dir_or(var: Option<OsString>, appdata: impl FnOnce() -> PathBuf) -> PathBuf {
    var.filter(|value| !value.is_empty())
        .map_or_else(|| appdata().join("sandbox"), PathBuf::from)
}

/// The Saltbox inventory holding `server_appdata_path` under `root`
/// (sb-go's `SaltboxInventoryConfigPath`).
#[must_use]
pub fn inventory_path(root: &Path) -> PathBuf {
    root.join("inventories/host_vars/localhost.yml")
}

/// sb's config file, relative to the appdata path.
const CONFIG_FILE: &str = "sb/config.toml";

/// Files larger than this are not sb's or Saltbox's: refused, not read whole.
/// The cap for any text sb reads (exec's captured output too), except the
/// inventory ([`read_inventory`]), which has none.
pub const MAX_FILE_BYTES: usize = 1 << 20;

/// The open flags for both files: never block (a FIFO, or a lease the
/// file's owner holds, must not hang every sb start, root's included;
/// `NONBLOCK` has no effect on reading a regular file), never become the
/// controlling terminal, and close on exec
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>).
fn read_flags() -> rustix::fs::OFlags {
    use rustix::fs::OFlags;
    OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC
}

/// The text of an opened file: [`read_opened_bytes`]'s bytes, in UTF-8.
fn read_opened(
    opened: rustix::io::Result<std::os::fd::OwnedFd>,
    cap: Option<usize>,
) -> Result<Option<String>, ConfigError> {
    read_opened_bytes(opened, cap)?
        .map(|bytes| String::from_utf8(bytes).map_err(|_| ConfigError::NotUtf8))
        .transpose()
}

/// `path`'s bytes, never through a link: a regular file (checked on the
/// handle, so there's no race) of at most `cap` bytes, opened as
/// [`read_small`] opens (never blocking, never the controlling terminal,
/// closed on exec) with `O_NOFOLLOW`; `None` when there is no such file.
/// For a file a root run reads from a directory others can write, whose
/// bytes needn't be text (completion's cleanup).
///
/// # Errors
///
/// [`ConfigError::Refused`] for a symbolic link (`ELOOP`),
/// [`ConfigError::NotAFile`], [`ConfigError::TooBig`], or
/// [`ConfigError::Read`] with the open's or read's error.
pub fn read_bytes_nofollow(path: &Path, cap: usize) -> Result<Option<Vec<u8>>, ConfigError> {
    match rustix::fs::open(
        path,
        read_flags().union(rustix::fs::OFlags::NOFOLLOW),
        rustix::fs::Mode::empty(),
    ) {
        Err(rustix::io::Errno::LOOP) => Err(ConfigError::Refused),
        opened => read_opened_bytes(opened, Some(cap)),
    }
}

/// Whether `path` is already a regular (non-symlink) file with exact mode
/// `mode` and exact bytes `expected`.
///
/// Opens once with `O_NOFOLLOW` and checks file type, mode, and length on the
/// opened descriptor before reading, avoiding both a separate `lstat` and a
/// check-then-open race.
#[must_use]
pub fn file_matches_nofollow(path: &Path, mode: u32, expected: &[u8]) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    let Ok(fd) = rustix::fs::open(
        path,
        read_flags().union(rustix::fs::OFlags::NOFOLLOW),
        rustix::fs::Mode::empty(),
    ) else {
        return false;
    };
    let file = std::fs::File::from(fd);
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.file_type().is_file()
        || metadata.permissions().mode() & 0o7777 != mode
        || metadata.len() != expected.len() as u64
    {
        return false;
    }
    let mut bytes = Vec::with_capacity(expected.len().saturating_add(1));
    if file
        .take((expected.len() as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    bytes == expected
}

/// The bytes of an opened file: a regular file (checked on the handle, so
/// there's no race) of at most `cap` bytes (`None`: any length).
fn read_opened_bytes(
    opened: rustix::io::Result<std::os::fd::OwnedFd>,
    cap: Option<usize>,
) -> Result<Option<Vec<u8>>, ConfigError> {
    let file = match opened {
        Ok(fd) => std::fs::File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(ConfigError::Read(errno.into())),
    };
    let metadata = file.metadata().map_err(ConfigError::Read)?;
    if !metadata.file_type().is_file() {
        return Err(ConfigError::NotAFile);
    }
    let mut bytes = Vec::new();
    match cap {
        Some(cap) => {
            // Room for the file as its metadata sizes it (at most the cap)
            // and one byte more, so `read_to_end` fills it in one read and
            // sees the end in the next: `Take` gives no size hint, and an
            // empty buffer grew from 32 bytes by doubling (5 to 11 reads a
            // file). A file that grew meanwhile is still read to its end
            // or the cap.
            let sized = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
            bytes.reserve_exact(sized.min(cap).saturating_add(1));
            file.take((cap as u64).saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(ConfigError::Read)?;
            if bytes.len() > cap {
                return Err(ConfigError::TooBig(cap));
            }
        }
        None => {
            (&file).read_to_end(&mut bytes).map_err(ConfigError::Read)?;
        }
    }
    Ok(Some(bytes))
}

/// `path`'s text, or `None` when there is no such file: a regular file of
/// at most 1 MiB in UTF-8, opened without blocking. For Saltbox's config
/// and schema files (their writer already controls root through Ansible,
/// and sb-go reads them the same way) and an `SB_CONFIG` path (the user's
/// own run).
///
/// # Errors
///
/// A [`ConfigError`] when the file can't be opened or read, isn't a regular
/// file, is over 1 MiB or isn't UTF-8.
pub fn read_small(path: &Path) -> Result<Option<String>, ConfigError> {
    read_opened(open_plain(path), Some(MAX_FILE_BYTES))
}

/// `path`'s text as [`read_small`] reads it, but a link at `path` itself
/// is refused, never opened (`O_NOFOLLOW`): for a file sb writes or a
/// checkout keeps as a plain file, in a folder another user owns, which
/// root reads (python-env's manifest and pin files). A link above `path`
/// is followed.
///
/// # Errors
///
/// As [`read_small`]; [`ConfigError::Refused`] for a link at `path`.
pub fn read_small_no_link(path: &Path) -> Result<Option<String>, ConfigError> {
    read_bytes_nofollow(path, MAX_FILE_BYTES)?
        .map(|bytes| String::from_utf8(bytes).map_err(|_| ConfigError::NotUtf8))
        .transpose()
}

/// The inventory's text (localhost.yml), as [`read_small`] reads a file
/// but of any length: the inventory is as long as its owner makes it
/// (hardening plan decision 41), and Ansible reads it whole. Its writer
/// already controls root through Ansible, as for [`read_small`]'s files.
/// The YAML read limits its nesting depth ([`yaml::MAX_DEPTH`]) and its
/// aliases (saphyr's budget), not its length: reading and parsing it
/// costs time and memory in proportion (about 4 times its size at the
/// peak for flat `key: value` lines since the event read, measured in the
/// platform note; nested anchors cost more, as for saphyr's loader), on
/// every sb start.
///
/// # Errors
///
/// A [`ConfigError`] when the file can't be opened or read, isn't a regular
/// file or isn't UTF-8.
pub fn read_inventory(path: &Path) -> Result<Option<String>, ConfigError> {
    read_opened(open_plain(path), None)
}

/// `path` opened with [`read_flags`], following links as sb-go does.
fn open_plain(path: &Path) -> rustix::io::Result<std::os::fd::OwnedFd> {
    rustix::fs::open(path, read_flags(), rustix::fs::Mode::empty())
}

/// `relative`'s text beneath `dir`, for the real config: its directory is
/// group-writable and root reads it, so the lookup refuses symlinks (a
/// link to a device would make root open it, and opening `/dev/watchdog`
/// arms it; a link to a root-only file would be read) and mount points (a
/// FUSE mount there could hang root's run), and must stay beneath `dir`:
/// `openat2` with `RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV | RESOLVE_BENEATH`
/// (Linux 5.6, below every supported Ubuntu;
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat2.html>). `dir` itself,
/// the appdata path, comes from the inventory and may be a link or mount.
fn read_beneath(dir: &Path, relative: &str) -> Result<Option<String>, ConfigError> {
    use rustix::fs::{Mode, OFlags, ResolveFlags};
    let dir_fd = match rustix::fs::open(
        dir,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(ConfigError::Read(errno.into())),
    };
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV | ResolveFlags::BENEATH;
    match rustix::fs::openat2(&dir_fd, relative, read_flags(), Mode::empty(), resolve) {
        // What the resolve flags refuse (openat2(2): ELOOP, EXDEV), said
        // plainly: a config kept as a symlink would otherwise warn "Too
        // many levels of symbolic links" on every run.
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::XDEV) => Err(ConfigError::Refused),
        opened => read_opened(opened, Some(MAX_FILE_BYTES)),
    }
}

/// `server_appdata_path` from `inventory`: an absolute value, cleaned; a
/// missing or unreadable file (read whole, at any length:
/// [`read_inventory`]), a file Ansible's loader refuses or a parse error
/// (a duplicate key included), or an empty or relative value all mean
/// `/opt`, as in sb-go. The YAML is what Ansible accepts
/// ([`inventory_appdata`]), as validate-config reads it, which reports the
/// refusals; unlike sb-go's yaml.v3, a second document and a tag Ansible's
/// loader has no constructor for (`!custom`) are refused, not ignored
/// (decisions 38 and 41). Like yaml.v3 it reads a scalar tagged `!unsafe`
/// or `!vault` as its string. Unlike yaml.v3, a merge
/// key (`<<`) isn't followed (saphyr has none); Saltbox's `host_vars` don't
/// use one. The inventory is Saltbox config, read with saphyr as the
/// capability map has it for Saltbox YAML
/// (<https://docs.rs/saphyr/0.3.3/saphyr/>); serde-saphyr would make sb
/// 741408 bytes bigger for this one key (ADR-004). Cleaning is std's
/// `Path::components` (repeated separators and `.` parts go:
/// <https://doc.rust-lang.org/std/path/struct.Path.html#method.components>);
/// unlike Go's `filepath.Clean` it keeps `..` (std's `normalize_lexically`
/// is unstable).
///
/// Every sb start reads it (the theme file is under the appdata path), and
/// a command may again: a text that can't hold the key isn't parsed
/// ([`may_hold_key`]), and the value of the last text parsed is kept for
/// the process ([`appdata_in`]).
#[must_use]
pub fn appdata_path(inventory: &Path) -> PathBuf {
    normalize_appdata(
        read_inventory(inventory)
            .ok()
            .flatten()
            .and_then(appdata_in),
    )
}

/// `server_appdata_path` from an already-prepared inventory
/// (`yaml::Prepared`), with [`appdata_path`]'s rules and `/opt` fallback
/// without re-reading from disk or re-running the YAML pre-pass.
#[must_use]
pub fn appdata_from_prepared(prepared: &yaml::Prepared) -> PathBuf {
    let text = prepared.text();
    if !may_hold_key(text) {
        return PathBuf::from("/opt");
    }
    if let Some(cached) = cached_appdata(text) {
        return cached;
    }
    let found = yaml::with_stack(prepared.depth(), || {
        let mut reader = appdata::Reader::default();
        prepared.load(&mut reader).ok()?;
        reader.finish().ok().flatten()
    })
    .ok()
    .flatten();
    normalize_appdata(found)
}

/// Cleans an absolute `server_appdata_path` value, falling back to `/opt`.
fn normalize_appdata(found: Option<String>) -> PathBuf {
    found
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map_or_else(|| PathBuf::from("/opt"), |path| path.components().collect())
}

/// The last inventory text parsed by [`appdata_in`] and its value.
static LAST_APPDATA: std::sync::Mutex<Option<(String, Option<String>)>> =
    std::sync::Mutex::new(None);

/// Cached, normalized [`appdata_in`] path when `text` matches the last text
/// parsed.
fn cached_appdata(text: &str) -> Option<PathBuf> {
    let last = LAST_APPDATA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    last.as_ref()
        .filter(|(seen, _)| seen == text)
        .map(|(_, value)| normalize_appdata(value.clone()))
}

/// [`inventory_appdata`]'s string for `text`, refusals as none: skipped
/// for a text that can't hold the key, and kept for the last text parsed,
/// so a command that reads the inventory after sb's start parses it no
/// second time. Why the text and not the path is the key: a playbook may
/// rewrite the file while sb runs, and reading it again costs a few
/// system calls, parsing it about 2 M instructions for a few KB of role
/// overrides (performance research, round 3).
fn appdata_in(text: String) -> Option<String> {
    if !may_hold_key(&text) {
        return None;
    }
    // A panic in an earlier parse leaves nothing half-written here: the
    // pair is set whole, after the parse.
    let mut last = LAST_APPDATA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((seen, value)) = last.as_ref()
        && *seen == text
    {
        return value.clone();
    }
    let value = inventory_appdata(&text).ok().flatten();
    *last = Some((text, value.clone()));
    value
}

/// Whether `text` can hold `server_appdata_path` as a key: it holds the
/// name, or a backslash, with which a double-quoted scalar can spell it
/// (`\x70`, an escaped line break). No other YAML form spells a key
/// without its characters in a row: a plain or single-quoted scalar
/// folds a line break into a space. A text that can't means `/opt`, as a
/// file sb can't read or parse does.
fn may_hold_key(text: &str) -> bool {
    text.contains(appdata::KEY) || text.contains('\\')
}

/// The string `server_appdata_path` holds in the inventory's `text`, if
/// it holds one. The text goes through [`yaml::prepare`] first, as
/// validate-config's does, so the two refuse the same files: what
/// Ansible's loader refuses (decisions 28 and 38). Neither the read
/// ([`read_inventory`]) nor the YAML read limits its length, only depth
/// ([`yaml::MAX_DEPTH`]): a deep file is loaded on
/// [`yaml::with_stack`]'s thread, where what is kept of it is dropped
/// too. Public so that sb-config's YAML corpus test can check that
/// agreement.
///
/// # Errors
///
/// What Ansible's loader refuses, and saphyr's loader's own errors, with
/// the line and column in `text`; a deep file whose thread couldn't start,
/// at its start.
pub fn inventory_appdata(text: &str) -> Result<Option<String>, yaml::Refusal> {
    match yaml::prepare_into(text, Some(appdata::Reader::default()))? {
        yaml::FirstPass::Loaded(reader) => reader.finish().map_err(|err| {
            let marker = err.marker();
            yaml::Refusal {
                line: marker.line(),
                column: marker.col() + 1,
                message: err.info().to_string(),
                kind: yaml::Refused::Syntax,
            }
        }),
        yaml::FirstPass::Reload(prepared) => {
            let refusal = |err: &saphyr_parser::ScanError| {
                let marker = prepared.original(err.marker());
                yaml::Refusal {
                    line: marker.line(),
                    column: marker.col() + 1,
                    message: err.info().to_string(),
                    kind: yaml::Refused::Syntax,
                }
            };
            let load = || {
                // The first document (`prepare` has refused a second), its
                // scalars as libyaml reads them, decided as saphyr's loader
                // decides but without its tree (`appdata`).
                let mut reader = appdata::Reader::default();
                prepared.load(&mut reader).map_err(|err| refusal(&err))?;
                reader.finish().map_err(|err| refusal(&err))
            };
            yaml::with_stack(prepared.depth(), load).unwrap_or_else(|err| {
                Err(yaml::Refusal {
                    line: 1,
                    column: 1,
                    message: format!("can't start the YAML reader's thread: {err}"),
                    kind: yaml::Refused::Syntax,
                })
            })
        }
    }
}

/// sb's config file under the appdata path.
#[must_use]
pub fn config_path(appdata: &Path) -> PathBuf {
    appdata.join(CONFIG_FILE)
}

/// What the theme file chose: the palette (a built-in theme with
/// overrides) and an optional colour profile (the environment wins).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeChoice {
    pub palette: Palette,
    pub color_profile: Option<Profile>,
}

/// Why the theme file couldn't be used. Every message is one line with any
/// control characters escaped: the file is group-writable (0664), and the
/// message reaches a terminal and the run log.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("can't read it: {0}")]
    Read(#[source] std::io::Error),
    #[error("isn't a regular file")]
    NotAFile,
    #[error("is reached through a symbolic link or another mount (refused: root reads this file)")]
    Refused,
    #[error("is bigger than {0} bytes")]
    TooBig(usize),
    #[error("isn't UTF-8")]
    NotUtf8,
    #[error("isn't a valid sb config{position}: {message}")]
    Parse { position: String, message: String },
    #[error("unknown theme {0:?} (built in: \"default\")")]
    UnknownTheme(String),
    #[error("unknown colour role {0:?}")]
    UnknownRole(String),
    #[error("{role}: {value:?} isn't a #RRGGBB colour")]
    BadColour { role: String, value: String },
    #[error("unknown colour profile {0:?} (truecolor, ansi256, ansi, ascii)")]
    UnknownProfile(String),
}

/// `text` on one line with control characters, invisible and direction
/// marks (which can reorder a line on screen) escaped, in std's
/// `char::escape_debug` forms
/// (<https://doc.rust-lang.org/std/primitive.char.html#method.escape_debug>);
/// it also escapes quotes and backslashes. A combining mark stays with
/// its base character (see [`escape`]).
#[must_use]
pub fn escape_controls(text: &str) -> String {
    escape(text, false)
}

/// `text` escaped character by character as `char::escape_debug` does,
/// except that a combining mark stays with its base character: one that
/// [`is_combining_mark`] shows as itself right after a character shown as
/// itself, and escapes at the start of `text` or after an escaped
/// character, where it would sit on the escape's last letter (plan
/// decision 40). With `quotes_as_they_are`, quotes, apostrophes and
/// backslashes pass as they are, and a mark after one is escaped.
///
/// Why not std's `str::escape_debug`: it left a mark after its first
/// character until Rust 1.100, which escapes every grapheme extender
/// (<https://github.com/rust-lang/rust/pull/158303>), so an NFD file name
/// would show as `Ame\u{301}lie`; cli-core's contract keeps it readable.
///
/// A text of printable ASCII that holds nothing to escape comes back as it
/// is, without a look at each character's Unicode properties (an ICU4X
/// set lookup per character, about 200 instructions: `sb list` escapes
/// every tag); no ASCII character is a combining mark
/// ([`shown_as_it_is`]).
pub(crate) fn escape(text: &str, quotes_as_they_are: bool) -> String {
    if text
        .bytes()
        .all(|byte| shown_as_it_is(byte, quotes_as_they_are))
    {
        return text.to_owned();
    }
    escape_each(text, quotes_as_they_are)
}

/// Whether `byte` is a character [`escape_each`] shows as itself whatever
/// comes before it: printable ASCII but for the quotes and the backslash
/// `char::escape_debug` escapes, and those too with `quotes_as_they_are`.
fn shown_as_it_is(byte: u8, quotes_as_they_are: bool) -> bool {
    matches!(byte, b' '..=b'~') && (quotes_as_they_are || !matches!(byte, b'\'' | b'"' | b'\\'))
}

/// [`escape`], character by character.
fn escape_each(text: &str, quotes_as_they_are: bool) -> String {
    let mut out = String::with_capacity(text.len());
    // Whether the last character went out as itself, a base a mark keeps.
    let mut base = false;
    for c in text.chars() {
        if quotes_as_they_are && matches!(c, '\'' | '"' | '\\') {
            out.push(c);
            base = false;
        } else if base && is_combining_mark(c) {
            out.push(c);
        } else {
            let shown = c.escape_debug();
            base = shown.len() == 1;
            out.extend(shown);
        }
    }
    out
}

/// A visible mark that joins the character before it: Unicode's
/// `Grapheme_Extend` (a combining accent, a Thai tone mark), less the
/// `Default_Ignorable_Code_Point` ones, which are invisible (variation
/// selectors, the zero-width non-joiner, the combining grapheme joiner,
/// tag characters) and stay escaped as std escapes them. No extender is
/// a control, private-use, whitespace or format character, so std's other
/// reasons to escape don't apply; the set is ICU4X's data, which can know
/// marks newer than std's own tables (Rust 1.99.1 escaped 37 of them as
/// unassigned). std's own test is private, so ICU4X decides
/// (<https://docs.rs/icu_properties/2.4.0/icu_properties/props/struct.GraphemeExtend.html>,
/// <https://docs.rs/icu_properties/2.4.0/icu_properties/props/struct.DefaultIgnorableCodePoint.html>).
fn is_combining_mark(c: char) -> bool {
    use icu_properties::CodePointSetData;
    use icu_properties::props::{DefaultIgnorableCodePoint, GraphemeExtend};
    CodePointSetData::new::<GraphemeExtend>().contains(c)
        && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

/// A toml error as one line: toml's own message (`Error::message`) and
/// the line and column of its span, not its Display, which quotes the
/// offending line verbatim
/// (<https://docs.rs/toml/1.1.8/toml/de/struct.Error.html>).
fn parse_error(text: &str, err: &toml::de::Error) -> ConfigError {
    let position = err.span().map_or_else(String::new, |span| {
        let before = &text[..text.floor_char_boundary(span.start.min(text.len()))];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        format!(" (line {line}, column {column})")
    });
    ConfigError::Parse {
        position,
        message: escape_controls(err.message()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    theme: ThemeSection,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeSection {
    name: Option<String>,
    color_profile: Option<String>,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

/// The theme the config at `config` chooses (an `SB_CONFIG` path); no
/// file means the built-in theme.
///
/// # Errors
///
/// A [`ConfigError`] when the file can't be read (see [`read_small`]),
/// isn't valid TOML, or names an unknown theme, colour role or profile, or
/// a colour that isn't #RRGGBB.
pub fn load_theme(config: &Path) -> Result<ThemeChoice, ConfigError> {
    parse_theme(read_small(config)?)
}

/// The theme `<appdata>/sb/config.toml` chooses, read beneath `appdata`
/// (see [`read_beneath`]); no file means the built-in theme.
///
/// # Errors
///
/// As [`load_theme`], and [`ConfigError::Refused`] when the file is reached
/// through a symbolic link or another mount.
pub fn load_theme_in(appdata: &Path) -> Result<ThemeChoice, ConfigError> {
    parse_theme(read_beneath(appdata, CONFIG_FILE)?)
}

fn parse_theme(text: Option<String>) -> Result<ThemeChoice, ConfigError> {
    let Some(text) = text else {
        return Ok(ThemeChoice::default());
    };
    let file: File = toml::from_str(&text).map_err(|err| parse_error(&text, &err))?;
    let mut palette = match file.theme.name.as_deref() {
        None | Some("default") => Palette::default(),
        Some(other) => return Err(ConfigError::UnknownTheme(other.to_string())),
    };
    for (name, value) in file.theme.colors {
        let role = Role::from_name(&name).ok_or_else(|| ConfigError::UnknownRole(name.clone()))?;
        let colour = hex_colour(&value).ok_or(ConfigError::BadColour { role: name, value })?;
        palette.set(role, colour);
    }
    let color_profile = file
        .theme
        .color_profile
        .map(|name| Profile::from_name(&name).ok_or(ConfigError::UnknownProfile(name)))
        .transpose()?;
    Ok(ThemeChoice {
        palette,
        color_profile,
    })
}

/// `#RRGGBB`. Why not a colour crate: this one format is all the theme
/// file takes; anstyle has no parser for it.
fn hex_colour(value: &str) -> Option<anstyle::RgbColor> {
    let digits = value.strip_prefix('#')?;
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some(anstyle::RgbColor(r, g, b))
}

#[cfg(test)]
mod tests;
