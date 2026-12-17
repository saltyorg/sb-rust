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
mod tests {
    use super::*;

    /// The Saltbox root: `SB_SALTBOX_DIR` when set and not empty, else
    /// `/srv/git/saltbox`; the inventory lives under it.
    #[test]
    fn the_saltbox_root_follows_sb_saltbox_dir() {
        assert_eq!(saltbox_dir(None), Path::new("/srv/git/saltbox"));
        assert_eq!(saltbox_dir(Some("".into())), Path::new("/srv/git/saltbox"));
        assert_eq!(saltbox_dir(Some("/tmp/sbx".into())), Path::new("/tmp/sbx"));
        assert_eq!(
            inventory_path(Path::new("/tmp/sbx")),
            Path::new("/tmp/sbx/inventories/host_vars/localhost.yml")
        );
    }

    /// The Sandbox checkout: `SB_SANDBOX_DIR` when set and not empty, else
    /// `<appdata>/sandbox`.
    #[test]
    fn the_sandbox_checkout_follows_sb_sandbox_dir() {
        let appdata = Path::new("/data/appdata");
        assert_eq!(
            sandbox_dir(None, appdata),
            Path::new("/data/appdata/sandbox")
        );
        assert_eq!(
            sandbox_dir(Some("".into()), appdata),
            Path::new("/data/appdata/sandbox")
        );
        assert_eq!(
            sandbox_dir(Some("/work/sandbox".into()), appdata),
            Path::new("/work/sandbox")
        );
        assert_eq!(
            sandbox_dir_or(Some("/work/sandbox".into()), || {
                panic!("appdata_path must not be called when SB_SANDBOX_DIR is set")
            }),
            Path::new("/work/sandbox")
        );
        assert_eq!(
            sandbox_dir_or(None, || appdata.to_path_buf()),
            Path::new("/data/appdata/sandbox")
        );
        assert_eq!(
            sandbox_dir_or(Some("".into()), || appdata.to_path_buf()),
            Path::new("/data/appdata/sandbox")
        );
    }

    /// `read`'s result, or a failure (not a hung test) when it blocks: a
    /// FIFO opened without `NONBLOCK` never returns.
    fn within_seconds<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(read()));
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("the read blocked")
    }

    fn file(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("write");
        path
    }

    /// sb-go's `loadServerAppdataPath`: the inventory's absolute
    /// `server_appdata_path`, cleaned; anything else means `/opt`.
    #[test]
    fn the_appdata_path_follows_sb_go() {
        let dir = tempfile::tempdir().expect("temp dir");
        let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
        assert_eq!(
            case("server_appdata_path: /data/appdata\n"),
            PathBuf::from("/data/appdata")
        );
        assert_eq!(
            case("server_appdata_path: /data//appdata/./\n"),
            PathBuf::from("/data/appdata")
        );
        assert_eq!(
            case("server_appdata_path: relative/path\n"),
            PathBuf::from("/opt")
        );
        assert_eq!(case("server_appdata_path: \"\"\n"), PathBuf::from("/opt"));
        assert_eq!(case("other: 1\n"), PathBuf::from("/opt"));
        assert_eq!(
            case("server_appdata_path: [not, a, string\n"),
            PathBuf::from("/opt")
        );
        assert_eq!(
            appdata_path(&dir.path().join("missing.yml")),
            PathBuf::from("/opt")
        );
    }

    /// The key spelled with escapes, which only a double-quoted scalar
    /// has, still counts: a text without the key's name is skipped only
    /// when it has no backslash either.
    #[test]
    fn a_key_spelled_with_escapes_is_still_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
        for text in [
            "\"server_appdata_\\x70ath\": /srv\n",
            "\"server_\\u0061ppdata_path\": /srv\n",
            // An explicit key may span lines; the escaped line break
            // joins them.
            "? \"server_appdata_\\\n  path\"\n: /srv\n",
        ] {
            assert!(!text.contains("server_appdata_path"), "{text:?}");
            assert_eq!(
                inventory_appdata(text).expect("reads"),
                Some("/srv".to_owned()),
                "{text:?}"
            );
            assert_eq!(case(text), PathBuf::from("/srv"), "{text:?}");
        }
    }

    /// Only a text with the key's name or a backslash is parsed: any
    /// other holds no key and means `/opt` (Saltbox's default inventory
    /// is a comment), whatever else is wrong with it.
    #[test]
    fn only_a_text_that_can_hold_the_key_is_parsed() {
        for text in [
            "",
            "# a comment\n",
            "other: 1\n",
            "[unclosed\n",
            "a: 1\na: 2\n",
            "x: !custom 1\n",
            "server_appdata: /srv\n",
        ] {
            assert!(!may_hold_key(text), "{text:?}");
            assert_eq!(appdata_in(text.to_owned()), None, "{text:?}");
            assert_eq!(inventory_appdata(text).ok().flatten(), None, "{text:?}");
        }
        for text in [
            "server_appdata_path: /srv\n",
            "# server_appdata_path\n",
            "x: \"\\t\"\n",
        ] {
            assert!(may_hold_key(text), "{text:?}");
        }
    }

    /// The value read last is kept for the same text, never for another:
    /// an inventory rewritten while sb runs (a playbook's) is read again.
    #[test]
    fn a_changed_inventory_is_read_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let inventory = file(dir.path(), "localhost.yml", "server_appdata_path: /a\n");
        assert_eq!(appdata_path(&inventory), PathBuf::from("/a"));
        assert_eq!(appdata_path(&inventory), PathBuf::from("/a"));
        file(dir.path(), "localhost.yml", "server_appdata_path: /b\n");
        assert_eq!(appdata_path(&inventory), PathBuf::from("/b"));
        file(dir.path(), "localhost.yml", "x: 1\n");
        assert_eq!(appdata_path(&inventory), PathBuf::from("/opt"));
        file(dir.path(), "localhost.yml", "server_appdata_path: /b\n");
        assert_eq!(appdata_path(&inventory), PathBuf::from("/b"));
    }

    /// yaml.v3 refuses a mapping with a duplicate key, so sb-go falls back
    /// to `/opt`. A second document, which sb-go ignored, is refused as
    /// Ansible's loader refuses it (decision 38): `/opt` too.
    #[test]
    fn duplicate_keys_and_extra_documents_mean_opt() {
        let dir = tempfile::tempdir().expect("temp dir");
        let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
        assert_eq!(
            case("server_appdata_path: /a\nserver_appdata_path: /b\n"),
            PathBuf::from("/opt")
        );
        for text in [
            "server_appdata_path: /a\n---\nserver_appdata_path: /b\n",
            "server_appdata_path: /a\n---\n[unclosed\n",
            "  server_appdata_path: /a\nx: 1\n",
        ] {
            assert_eq!(case(text), PathBuf::from("/opt"), "{text:?}");
        }
        assert_eq!(
            case("server_appdata_path: /a\n...\n# c\n"),
            PathBuf::from("/a")
        );
        // A tag Ansible's loader has no constructor for is refused
        // (decision 41); its own `!unsafe` and `!vault` are read, as
        // yaml.v3 decodes them, into the string.
        assert_eq!(
            case("server_appdata_path: !custom /srv\n"),
            PathBuf::from("/opt")
        );
        for text in [
            "server_appdata_path: !unsafe /srv\n",
            "server_appdata_path: !vault /srv\n",
        ] {
            assert_eq!(case(text), PathBuf::from("/srv"), "{text:?}");
        }
        // A block scalar at the end without a final line break has none,
        // as in libyaml and yaml.v3.
        assert_eq!(
            inventory_appdata("server_appdata_path: |\n  /srv").expect("reads"),
            Some("/srv".to_string())
        );
    }

    /// The inventory read refuses what Ansible's loader refuses at the line
    /// and column validate-config gives, saphyr's loader errors included.
    #[test]
    fn the_inventory_read_says_where_it_refuses() {
        let at = |text: &str| {
            let refusal = inventory_appdata(text).expect_err(text);
            (refusal.line, refusal.column)
        };
        assert_eq!(at("a: 1\n---\nb: 2\n"), (2, 1));
        assert_eq!(at("a: 1\n: x\n"), (2, 1));
        assert_eq!(at("a: [\n  1,\n  2\n"), (4, 1));
        assert_eq!(at("a: *nowhere\n"), (1, 4));
        assert_eq!(
            inventory_appdata("server_appdata_path: [\n  1]\n"),
            Ok(None)
        );
    }

    /// The read as it was before `appdata`'s receiver: saphyr's own
    /// loader and its tree, the oracle the receiver must match.
    fn by_the_loader(text: &str) -> Result<Option<String>, yaml::Refusal> {
        let prepared = yaml::prepare(text)?;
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
            let mut loader = saphyr::YamlLoader::<saphyr::YamlOwned>::default();
            prepared.load(&mut loader).map_err(|err| refusal(&err))?;
            if let Some(err) = loader.error() {
                return Err(refusal(err));
            }
            Ok(loader
                .into_documents()
                .into_iter()
                .next()
                .and_then(|document| {
                    let value = document.as_mapping_get("server_appdata_path")?;
                    value
                        .get_tagged_node()
                        .unwrap_or(value)
                        .as_str()
                        .map(str::to_string)
                }))
        };
        yaml::with_stack(prepared.depth(), load).expect("thread")
    }

    /// The event reader decides as saphyr's loader does, case by case:
    /// the value (plain, quoted, tagged, through an alias, under an
    /// anchored root), what isn't a string, the duplicate keys anywhere
    /// (scalar, tagged, aliased and collection keys, a key the loader
    /// can't parse, which leaves the key's place open), and the alias
    /// budget.
    #[test]
    fn the_event_read_matches_the_loader() {
        use std::fmt::Write as _;
        let bomb = {
            let mut text = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
            for i in 1..6 {
                let prev = i - 1;
                let aliases = vec![format!("*a{prev}"); 10].join(", ");
                writeln!(text, "a{i}: &a{i} [{aliases}]").expect("a String");
            }
            text.push_str("server_appdata_path: /srv\n");
            text
        };
        let cases = [
            "server_appdata_path: /srv\n",
            "server_appdata_path: '/srv'\nx: 1\n",
            "x: {a: 1, b: [1, 2]}\nserver_appdata_path: \"/srv\"\n",
            "server_appdata_path: !!str /srv\n",
            "server_appdata_path: !unsafe /srv\n",
            "server_appdata_path: 12\n",
            "server_appdata_path: ~\n",
            "server_appdata_path: [a]\n",
            "server_appdata_path: {a: b}\n",
            "server_appdata_path: !unsafe [a]\n",
            "'server_appdata_path': /srv\n",
            "!!str server_appdata_path: /srv\n",
            "!unsafe server_appdata_path: /srv\n",
            "x: &p /srv\nserver_appdata_path: *p\n",
            "x: &p [/srv]\nserver_appdata_path: *p\n",
            "&root\nserver_appdata_path: /srv\ny: 1\n",
            "&root\nserver_appdata_path: /srv\nserver_appdata_path: /x\n",
            "- server_appdata_path: /srv\n",
            "/srv\n",
            "",
            "# only a comment\n",
            "server_appdata_path: /srv\nserver_appdata_path: /x\n",
            "a: 1\nb:\n  c: 1\n  c: 2\nserver_appdata_path: /srv\n",
            "a: 1\n'a': 2\n",
            "1: a\n'1': b\n",
            "1: a\n01: b\n",
            "a: 1\n!!str a: 2\n",
            "a: 1\n!unsafe a: 2\n",
            "x: &k a\n*k : 1\n",
            "l:\n  - {a: 1, a: 2}\n",
            "l: [{a: 1}, {a: 1}]\nserver_appdata_path: /srv\n",
            "!!int abc: [1]\nserver_appdata_path: /srv\n",
            "!!int abc: {k: v}\nv2: w\nserver_appdata_path: /srv\n",
            "!!int abc: x\n!!int def: y\nserver_appdata_path: /srv\n",
            "m:\n  !!int abc: [1]\n  [1]: z\nserver_appdata_path: /srv\n",
            "a: &x {k: v}\nb: *x\nc: *x\nserver_appdata_path: /srv\n",
            "a: !custom [1]\n",
            // A tagged root is the tag's, not a mapping, to the lookup.
            "--- !unsafe\nserver_appdata_path: /srv\n",
            "!unsafe\nserver_appdata_path: /srv\n",
            "--- !vault\nserver_appdata_path: /srv\n",
            "--- !\nserver_appdata_path: /srv\n",
            "!unsafe {server_appdata_path: /srv}\n",
            "--- !!map\nserver_appdata_path: /srv\n",
            "--- !unsafe &r\nserver_appdata_path: /srv\n",
            "--- !!map &r\nserver_appdata_path: /srv\n",
            bomb.as_str(),
        ];
        // The alias budget counts through tags, as the loader's does.
        let tagged_bomb = bomb
            .replace("&a", "!unsafe &a")
            .replace(": !unsafe &a", ": &a !unsafe");
        let budget = |tag: &str, outer: bool, aliases: usize| {
            let items = vec!["x"; 9_999].join(", ");
            let list = if outer {
                format!("[{tag} [{items}]]")
            } else {
                format!("{tag} [{items}]")
            };
            let mut text = format!("a: &a {list}\n");
            for k in 0..aliases {
                writeln!(text, "k{k}: *a").expect("a String");
            }
            text.push_str("server_appdata_path: /srv\n");
            text
        };
        let mut generated = vec![tagged_bomb];
        for tag in ["", "!unsafe"] {
            for outer in [false, true] {
                for aliases in [9, 10, 11] {
                    generated.push(budget(tag, outer, aliases));
                }
            }
        }
        generated.push(
            budget("", false, 0)
                .replace("[x,", "!unsafe {m: [x,")
                .replace(", x]", ", x]}"),
        );
        for text in cases
            .iter()
            .copied()
            .chain(generated.iter().map(String::as_str))
        {
            assert_eq!(inventory_appdata(text), by_the_loader(text), "{text:.200?}");
        }
        assert!(by_the_loader(&bomb).is_err(), "the bomb trips the budget");
        // The budget's edge: 10 copies of 10,000 nodes read, 11 refuse.
        std::assert_matches!(by_the_loader(&budget("", false, 10)), Ok(_));
        std::assert_matches!(by_the_loader(&budget("", false, 11)), Err(_));
        std::assert_matches!(by_the_loader(&budget("!unsafe", false, 11)), Err(_));
    }

    /// Every case of sb-config's YAML corpus (`crates/config/tests/
    /// yaml-corpus/cases`, the shapes Ansible's acceptance was checked on),
    /// with and without `server_appdata_path` added, reads the same both
    /// ways.
    #[test]
    fn the_yaml_corpus_reads_as_the_loader_reads_it() {
        let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/tests/yaml-corpus/cases");
        let mut read = 0;
        for entry in std::fs::read_dir(cases).expect("the corpus") {
            let path = entry.expect("an entry").path();
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for text in [text.clone(), format!("server_appdata_path: /srv\n{text}")] {
                assert_eq!(
                    inventory_appdata(&text),
                    by_the_loader(&text),
                    "{}",
                    path.display()
                );
            }
            read += 1;
        }
        assert!(read > 50, "{read}");
    }

    /// The inventory follow-up's shape, larger: a long flat inventory with
    /// its key last, read the same both ways.
    #[test]
    fn a_long_inventory_reads_as_the_loader_reads_it() {
        use std::fmt::Write as _;
        let mut text = String::new();
        for i in 0..50_000 {
            writeln!(text, "role_{i}: {{a: {i}, b: [x, y]}}").expect("a String");
        }
        text.push_str("server_appdata_path: /data\n");
        assert_eq!(inventory_appdata(&text), Ok(Some("/data".to_string())));
        assert_eq!(inventory_appdata(&text), by_the_loader(&text));
    }

    /// Depth is limited, never length: a 40 KB `- - - …` inventory, which
    /// overflowed the stack before, is read on the deep stack, and one
    /// past `MAX_DEPTH` is refused where it goes too deep.
    #[test]
    fn a_deep_inventory_is_read_or_refused_without_overflow() {
        let deep = |n: usize| format!("x:\n  {}v\nserver_appdata_path: /data\n", "- ".repeat(n));
        assert_eq!(
            inventory_appdata(&deep(20_000)),
            Ok(Some("/data".to_string()))
        );
        assert_eq!(
            inventory_appdata(&deep(yaml::MAX_DEPTH - 1)),
            Ok(Some("/data".to_string()))
        );
        let refusal = inventory_appdata(&deep(yaml::MAX_DEPTH)).expect_err("too deep");
        assert_eq!(
            (refusal.line, refusal.column),
            (2, 3 + 2 * (yaml::MAX_DEPTH - 1))
        );
        assert!(refusal.message.starts_with("nested deeper than"));
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(
            appdata_path(&file(dir.path(), "localhost.yml", &deep(20_000))),
            PathBuf::from("/data")
        );
    }

    /// The inventory is read as Ansible reads it (decision 28): a layout
    /// libyaml accepts and saphyr alone refuses keeps its appdata path,
    /// and a tab libyaml refuses means `/opt`, as a parse error does.
    #[test]
    fn the_inventory_is_read_as_ansible_reads_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
        assert_eq!(
            case("domains: [\n  \"a\",\n]\nserver_appdata_path: /data\n"),
            PathBuf::from("/data")
        );
        assert_eq!(
            case("server_appdata_path:\t/data\n"),
            PathBuf::from("/data")
        );
        assert_eq!(
            case("server_appdata_path: /data\n\t\nx: 1\n"),
            PathBuf::from("/opt")
        );
    }

    #[test]
    fn the_config_lives_in_sb_under_appdata() {
        assert_eq!(
            config_path(Path::new("/opt")),
            PathBuf::from("/opt/sb/config.toml")
        );
        assert_eq!(
            config_path(Path::new("/opt")),
            Path::new("/opt").join(CONFIG_FILE)
        );
    }

    /// No file means the built-in theme, with no profile set.
    #[test]
    fn no_file_means_the_built_in_theme() {
        let dir = tempfile::tempdir().expect("temp dir");
        let choice = load_theme(&dir.path().join("config.toml")).expect("no file is fine");
        assert_eq!(choice, ThemeChoice::default());
        assert_eq!(choice.palette, Palette::default());
        assert_eq!(choice.color_profile, None);
    }

    /// A named built-in theme plus per-role overrides, and a profile.
    #[test]
    fn a_theme_names_a_built_in_and_overrides_roles() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(
            dir.path(),
            "config.toml",
            "[theme]\nname = \"default\"\ncolor_profile = \"ansi256\"\n\n[theme.colors]\nproblem = \"#ff0000\"\nok = \"#00FF00\"\n",
        );
        let choice = load_theme(&path).expect("valid");
        assert_eq!(
            choice.palette.get(Role::Problem),
            anstyle::RgbColor(0xFF, 0, 0)
        );
        assert_eq!(choice.palette.get(Role::Ok), anstyle::RgbColor(0, 0xFF, 0));
        assert_eq!(
            choice.palette.get(Role::Muted),
            Palette::default().get(Role::Muted)
        );
        assert_eq!(choice.color_profile, Some(crate::theme::Profile::Ansi256));
    }

    /// Mistakes are errors with the reason; the caller warns and falls back.
    #[test]
    fn mistakes_are_errors_that_say_what() {
        let dir = tempfile::tempdir().expect("temp dir");
        let error = |text: &str| {
            load_theme(&file(dir.path(), "config.toml", text))
                .expect_err("invalid")
                .to_string()
        };
        assert!(error("[theme]\nname = \"solarized\"\n").contains("unknown theme \"solarized\""));
        assert!(
            error("[theme.colors]\nproblme = \"#ff0000\"\n")
                .contains("unknown colour role \"problme\"")
        );
        assert!(
            error("[theme.colors]\nproblem = \"red\"\n").contains("\"red\" isn't a #RRGGBB colour")
        );
        assert!(error("[theme.colors]\nproblem = \"#ff00\"\n").contains("isn't a #RRGGBB colour"));
        assert!(error("[thme]\n").contains("unknown field"));
        assert!(error("[theme\n").contains("isn't a valid sb config"));
        assert!(
            error("[theme]\ncolor_profile = \"bogus\"\n")
                .contains("unknown colour profile \"bogus\"")
        );
    }

    /// A config that exists but isn't a file (here a directory) is an
    /// error, not "no file".
    #[test]
    fn a_directory_config_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let err = load_theme(dir.path()).expect_err("a directory");
        assert!(err.to_string().contains("isn't a regular file"), "{err}");
    }

    /// A path that can't be opened for another reason than "missing" (here
    /// it runs through a file) is an error too.
    #[test]
    fn a_config_that_cant_be_opened_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let not_a_dir = file(dir.path(), "plain", "");
        let err = load_theme(&not_a_dir.join("config.toml")).expect_err("ENOTDIR");
        assert!(err.to_string().contains("can't read it"), "{err}");
    }

    /// The byte reader, never through a link: a regular file's bytes (at
    /// the cap too); a link refused as one, a FIFO at once as not a file,
    /// a file over the cap as too big, a missing one as none; bytes that
    /// aren't UTF-8 are read.
    #[test]
    fn the_byte_reader_follows_no_link_and_keeps_to_the_cap() {
        let dir = tempfile::tempdir().expect("dir");
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("plain"), b"\xff\xfe").expect("plain");
        assert_eq!(
            read_bytes_nofollow(&at("plain"), 2).expect("read"),
            Some(b"\xff\xfe".to_vec())
        );
        assert!(matches!(
            read_bytes_nofollow(&at("plain"), 1),
            Err(ConfigError::TooBig(1))
        ));
        std::os::unix::fs::symlink(at("plain"), at("link")).expect("link");
        assert!(matches!(
            read_bytes_nofollow(&at("link"), 2),
            Err(ConfigError::Refused)
        ));
        rustix::fs::mknodat(
            rustix::fs::CWD,
            at("fifo"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o644),
            0,
        )
        .expect("fifo");
        assert!(matches!(
            read_bytes_nofollow(&at("fifo"), 2),
            Err(ConfigError::NotAFile)
        ));
        assert!(matches!(read_bytes_nofollow(&at("missing"), 2), Ok(None)));
        assert!(matches!(
            read_bytes_nofollow(&at("missing/below"), 2),
            Ok(None)
        ));
        std::fs::create_dir(at("dir")).expect("dir");
        assert!(matches!(
            read_bytes_nofollow(&at("dir"), 2),
            Err(ConfigError::NotAFile)
        ));
    }

    /// A FIFO (or device) in the config's place must not hang sb: every
    /// command reads it at startup, and the directory is group-writable.
    #[test]
    fn a_fifo_is_refused_without_hanging() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fifo = dir.path().join("config.toml");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .expect("mkfifo");
        let path = fifo.clone();
        let err = within_seconds(move || load_theme(&path)).expect_err("not a regular file");
        assert!(err.to_string().contains("isn't a regular file"), "{err}");
        assert_eq!(
            within_seconds(move || appdata_path(&fifo)),
            PathBuf::from("/opt")
        );
    }

    /// `read_small_no_link` reads a small regular file, has nothing for a
    /// missing one, and refuses a link (here to a device, never opened),
    /// a FIFO (at once) and a file over the cap.
    #[test]
    fn a_read_with_no_link_refuses_a_link_and_a_fifo() {
        let dir = tempfile::tempdir().expect("temp dir");
        let plain = file(dir.path(), "plain", "3.12.7\n");
        assert_eq!(
            read_small_no_link(&plain).expect("read").as_deref(),
            Some("3.12.7\n")
        );
        assert!(
            read_small_no_link(&dir.path().join("missing"))
                .expect("none")
                .is_none()
        );
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/dev/zero", &link).expect("link");
        assert!(matches!(
            within_seconds(move || read_small_no_link(&link)),
            Err(ConfigError::Refused)
        ));
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .expect("mkfifo");
        assert!(matches!(
            within_seconds(move || read_small_no_link(&fifo)),
            Err(ConfigError::NotAFile)
        ));
        let big = file(dir.path(), "big", &" ".repeat(MAX_FILE_BYTES + 1));
        assert!(matches!(
            read_small_no_link(&big),
            Err(ConfigError::TooBig(MAX_FILE_BYTES))
        ));
        let bad_utf8 = dir.path().join("bad-utf8");
        std::fs::write(&bad_utf8, [0xff, 0xfe]).expect("write");
        assert!(matches!(
            read_small_no_link(&bad_utf8),
            Err(ConfigError::NotUtf8)
        ));
    }

    /// Content toml does echo back (a quoted key's escapes) is escaped, and
    /// so is content in the other messages.
    #[test]
    fn echoed_content_is_escaped() {
        let dir = tempfile::tempdir().expect("temp dir");
        let key = file(
            dir.path(),
            "key.toml",
            "[theme]\n\"a\\u001b]0;pwn\\u0007\" = 1\n",
        );
        let message = load_theme(&key).expect_err("unknown key").to_string();
        assert!(!message.chars().any(char::is_control), "{message:?}");
        assert!(
            message.contains("\\u{1b}") && message.contains("line 2, column 1"),
            "{message:?}"
        );
        let value = file(
            dir.path(),
            "value.toml",
            "[theme]\nname = \"\\u001b[31m\"\n",
        );
        let message = load_theme(&value).expect_err("unknown theme").to_string();
        assert!(!message.chars().any(char::is_control), "{message:?}");
    }

    /// The real config is opened beneath the appdata path, refusing
    /// symlinks: a link to a device must not make root open the device
    /// (opening `/dev/watchdog` arms it), and a link to a root-only file
    /// must not be read.
    #[test]
    fn the_config_beneath_appdata_refuses_symlinks() {
        let appdata = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
        std::os::unix::fs::symlink("/dev/null", appdata.path().join("sb/config.toml"))
            .expect("symlink");
        let err = load_theme_in(appdata.path()).expect_err("a symlink");
        assert_eq!(
            err.to_string(),
            "is reached through a symbolic link or another mount (refused: root reads this file)"
        );
    }

    #[test]
    fn a_symlinked_sb_directory_is_refused() {
        let appdata = tempfile::tempdir().expect("temp dir");
        let elsewhere = tempfile::tempdir().expect("temp dir");
        file(elsewhere.path(), "config.toml", "[theme]\n");
        std::os::unix::fs::symlink(elsewhere.path(), appdata.path().join("sb")).expect("symlink");
        assert!(matches!(
            load_theme_in(appdata.path()),
            Err(ConfigError::Refused)
        ));
    }

    /// A link that stays beneath appdata is refused too (`BENEATH` alone
    /// would follow it).
    #[test]
    fn a_relative_symlink_beneath_appdata_is_refused() {
        let appdata = tempfile::tempdir().expect("temp dir");
        let sb = appdata.path().join("sb");
        std::fs::create_dir(&sb).expect("mkdir");
        file(&sb, "real.toml", "[theme]\n");
        std::os::unix::fs::symlink("real.toml", sb.join("config.toml")).expect("symlink");
        assert!(matches!(
            load_theme_in(appdata.path()),
            Err(ConfigError::Refused)
        ));
    }

    /// A mount point on the way is refused (a FUSE mount could hang root's
    /// run). `/proc` is its own mount on every Linux host; `proc/version`
    /// is a plain file (`proc/self` would be refused as a link).
    #[test]
    fn crossing_a_mount_is_refused() {
        assert!(matches!(
            read_beneath(Path::new("/"), "proc/version"),
            Err(ConfigError::Refused)
        ));
    }

    /// An appdata path that isn't a directory can't be read beneath.
    #[test]
    fn an_appdata_file_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let not_a_dir = file(dir.path(), "appdata", "");
        let err = load_theme_in(&not_a_dir).expect_err("not a directory");
        assert!(err.to_string().contains("can't read it"), "{err}");
    }

    /// The root path (openat2) opens a FIFO without blocking and refuses
    /// it, as the `SB_CONFIG` path does.
    #[test]
    fn a_fifo_beneath_appdata_is_refused_without_hanging() {
        let appdata = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            appdata.path().join(CONFIG_FILE),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .expect("mkfifo");
        let path = appdata.path().to_path_buf();
        assert!(matches!(
            within_seconds(move || load_theme_in(&path)),
            Err(ConfigError::NotAFile)
        ));
    }

    /// The normal cases: a real file beneath appdata, and none at all.
    #[test]
    fn the_config_beneath_appdata_is_read() {
        let appdata = tempfile::tempdir().expect("temp dir");
        assert_eq!(
            load_theme_in(appdata.path()).expect("no file"),
            ThemeChoice::default()
        );
        std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
        file(
            &appdata.path().join("sb"),
            "config.toml",
            "[theme.colors]\nok = \"#000001\"\n",
        );
        let choice = load_theme_in(appdata.path()).expect("valid");
        assert_eq!(choice.palette.get(Role::Ok), anstyle::RgbColor(0, 0, 1));
    }

    /// A combining mark stays with its base character (an NFD file name)
    /// and is escaped where it has none: at the start, or after an
    /// escaped quote (plan decision 40).
    #[test]
    fn combining_marks_stay_with_their_base() {
        assert_eq!(escape_controls("Ame\u{301}lie.mkv"), "Ame\u{301}lie.mkv");
        assert_eq!(escape_controls("\u{301}\"\u{301}"), "\\u{301}\\\"\\u{301}");
    }

    /// No mark the escaper keeps as itself is a control, separator,
    /// format, private-use or unassigned character, a direction control
    /// or an invisible one, over every character (a guard on an ICU4X
    /// data update).
    #[test]
    fn no_kept_mark_can_disturb_a_line() {
        use icu_properties::props::{
            BidiControl, DefaultIgnorableCodePoint, GeneralCategory as Gc,
        };
        use icu_properties::{CodePointMapData, CodePointSetData};
        let kept: Vec<char> = (char::MIN..=char::MAX)
            .filter(|&c| is_combining_mark(c))
            .collect();
        assert!(kept.len() > 1000, "{}", kept.len());
        for c in kept {
            let category = CodePointMapData::<Gc>::new().get(c);
            assert!(
                !matches!(
                    category,
                    Gc::Unassigned
                        | Gc::SpaceSeparator
                        | Gc::LineSeparator
                        | Gc::ParagraphSeparator
                        | Gc::Control
                        | Gc::Format
                        | Gc::PrivateUse
                        | Gc::Surrogate
                ) && !CodePointSetData::new::<BidiControl>().contains(c)
                    && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c),
                "{c:?} {category:?}"
            );
        }
    }

    /// Printable ASCII but for the quotes and the backslash (and those
    /// too with `quotes_as_they_are`) is exactly what the character by
    /// character escape shows as it is: the fast path's test, for each
    /// byte below 128 in both modes.
    #[test]
    fn the_ascii_fast_path_takes_what_is_shown_as_it_is() {
        for byte in 0..=0x7f_u8 {
            let text = char::from(byte).to_string();
            for quotes_as_they_are in [false, true] {
                assert_eq!(
                    shown_as_it_is(byte, quotes_as_they_are),
                    escape_each(&text, quotes_as_they_are) == text,
                    "{byte:#04x} {quotes_as_they_are}"
                );
            }
        }
    }

    /// A text of printable ASCII escapes as it did character by
    /// character, the quotes and the backslash included, in both modes;
    /// one character outside it sends the whole text through that path.
    #[test]
    fn ascii_text_escapes_as_each_character_does() {
        let printable: String = (b' '..=b'~').map(char::from).collect();
        for text in [
            printable.as_str(),
            "plex",
            "sandbox-plex,sonarr",
            "it's \"quoted\" \\ here",
            "tab\there",
            "e\u{301}",
            "",
        ] {
            for quotes_as_they_are in [false, true] {
                assert_eq!(
                    escape(text, quotes_as_they_are),
                    escape_each(text, quotes_as_they_are),
                    "{text:?} {quotes_as_they_are}"
                );
            }
        }
        assert_eq!(escape_controls("it's"), "it\\'s");
        assert_eq!(escape("a\"b", true), "a\"b");
    }

    /// Invisible direction marks could reorder a warning line on screen.
    #[test]
    fn direction_marks_are_escaped() {
        assert_eq!(
            escape_controls("a\u{202e}b\u{2066}c"),
            "a\\u{202e}b\\u{2066}c"
        );
        // Marks the first hand-written list missed: Arabic letter mark,
        // zero-width space, byte order mark.
        let marks = escape_controls("\u{61c}\u{200b}\u{feff}");
        assert!(
            !marks.contains(['\u{61c}', '\u{200b}', '\u{feff}']),
            "{marks:?}"
        );
    }

    /// One byte over the limit is refused.
    #[test]
    fn one_byte_over_the_limit_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let comment = format!("#{}\n", "x".repeat(MAX_FILE_BYTES - 1));
        assert_eq!(comment.len(), MAX_FILE_BYTES + 1);
        std::assert_matches!(
            load_theme(&file(dir.path(), "config.toml", &comment)),
            Err(_)
        );
    }

    /// Bytes that aren't UTF-8 say so, rather than reading like a
    /// permissions problem.
    #[test]
    fn non_utf8_says_so() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, b"[theme]\nname = \"\xff\"\n").expect("write");
        let message = load_theme(&path).expect_err("not UTF-8").to_string();
        assert!(message.contains("isn't UTF-8"), "{message}");
    }

    /// The limit is a size, not a cut: a file of exactly the limit is read.
    #[test]
    fn a_file_of_exactly_the_limit_is_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let comment = format!("#{}\n", "x".repeat(MAX_FILE_BYTES - 2));
        assert_eq!(comment.len(), MAX_FILE_BYTES);
        std::assert_matches!(
            load_theme(&file(dir.path(), "config.toml", &comment)),
            Ok(_)
        );
    }

    /// The position is the line and column (1-based) where toml found the
    /// mistake.
    #[test]
    fn the_position_is_exact() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(
            dir.path(),
            "config.toml",
            "[theme]\nname = \"default\"\n  bogus = 1\n",
        );
        let message = load_theme(&path).expect_err("unknown key").to_string();
        assert!(message.contains("(line 3, column 3)"), "{message}");
    }

    /// The file is 0664: whatever it holds must not reach a terminal or the
    /// log as control characters. Errors are one line, with the position.
    #[test]
    fn errors_are_one_line_without_control_characters() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(
            dir.path(),
            "config.toml",
            "[theme]\nx\x1b[31m = 1\n# \x1b]0;pwn\x07\n",
        );
        let message = load_theme(&path).expect_err("invalid").to_string();
        assert!(!message.chars().any(char::is_control), "{message:?}");
        assert!(message.contains("line 2"), "{message:?}");
    }

    /// Bigger than any real file: invalid, not read whole.
    #[test]
    fn an_oversized_file_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let big = format!("# {}\n", "x".repeat(MAX_FILE_BYTES));
        let message = load_theme(&file(dir.path(), "config.toml", &big))
            .expect_err("too big")
            .to_string();
        assert!(message.contains("bigger than"), "{message}");
    }

    /// The inventory has no length cap (decision 41): one well over the
    /// cap is read whole, its last key included.
    #[test]
    fn the_inventory_has_no_length_cap() {
        use std::fmt::Write as _;
        let dir = tempfile::tempdir().expect("temp dir");
        let mut long = String::new();
        for i in 0..200_000 {
            writeln!(long, "key_{i}: value").expect("a String");
        }
        assert!(long.len() > 3 * MAX_FILE_BYTES, "{}", long.len());
        let inventory = file(
            dir.path(),
            "localhost.yml",
            &format!("{long}server_appdata_path: /data\n"),
        );
        std::assert_matches!(read_inventory(&inventory).expect("read"), Some(_));
        std::assert_matches!(read_small(&inventory), Err(_));
        assert_eq!(appdata_path(&inventory), PathBuf::from("/data"));
    }

    /// A `usize::MAX` cap saturates rather than overflowing `cap as u64 + 1`.
    #[test]
    fn read_bytes_nofollow_accepts_usize_max_cap() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(dir.path(), "small.txt", "hello");
        assert_eq!(
            read_bytes_nofollow(&path, usize::MAX).expect("read"),
            Some(b"hello".to_vec())
        );
    }

    /// A file that needs rewriting (tab after `:`) and also has a duplicate
    /// key takes the reload path and still reports the original position.
    #[test]
    fn rewritten_inventory_reports_duplicate_key_on_reload_path() {
        let err = inventory_appdata("server_appdata_path:\t/data\nserver_appdata_path:\t/other\n")
            .expect_err("duplicate key");
        assert_eq!(err.line, 2);
        assert_eq!(err.column, 1);
        assert!(err.message.contains("duplicated key"), "{err}");
    }

    #[test]
    fn appdata_from_prepared_matches_appdata_path_and_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (text, expected) in [
            ("other: 1\n", "/opt"),
            ("server_appdata_path: /srv/appdata/.\n", "/srv/appdata"),
            ("server_appdata_path: relative/path\n", "/opt"),
            (
                "\"server_appdata_\\x70ath\": /srv/escaped\n",
                "/srv/escaped",
            ),
        ] {
            let prepared = yaml::prepare(text).expect("prepared");
            assert_eq!(
                appdata_from_prepared(&prepared),
                PathBuf::from(expected),
                "{text}"
            );
            // Populate LAST_APPDATA via appdata_path, then verify the cache hit
            // returns the same normalized path.
            let inv = file(dir.path(), "localhost.yml", text);
            assert_eq!(appdata_path(&inv), PathBuf::from(expected), "{text}");
            assert_eq!(
                appdata_from_prepared(&prepared),
                PathBuf::from(expected),
                "cached: {text}"
            );
        }
    }

    #[test]
    fn file_matches_nofollow_checks_type_mode_length_and_bytes() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(dir.path(), "stub", "same");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert!(file_matches_nofollow(&path, 0o644, b"same"));
        assert!(!file_matches_nofollow(&path, 0o755, b"same"));
        assert!(!file_matches_nofollow(&path, 0o644, b"diff"));
        assert!(!file_matches_nofollow(&path, 0o644, b"shorter"));
        assert!(!file_matches_nofollow(
            &dir.path().join("missing"),
            0o644,
            b"same"
        ));
        assert!(!file_matches_nofollow(dir.path(), 0o755, b""));

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).expect("symlink");
        assert!(!file_matches_nofollow(&link, 0o644, b"same"));
    }
}
