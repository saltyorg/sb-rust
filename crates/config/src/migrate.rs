//! motd.yml's migration from its older format (motd spec, decision 4;
//! the maintainer, 2026-11-15): validate-config, and the validation in
//! `sb update`, rewrite an old-format motd.yml to the current one before
//! they check it.
//!
//! - **Old format:** any of the eleven app sections holds a non-empty
//!   list, Saltbox's schema up to d7eb9712 (2025-12-04, "V4"), whose
//!   template wrote `plex: [ {name, url, token} ]`. 10916e7a moved each
//!   list under `{enabled, instances}`, with the items unchanged.
//! - **Rule:** the file must pass V4's schema as it stands, each such
//!   section is wrapped as `{instances: <list>}` (`enabled` absent, which
//!   is on), and the result must pass the current schema (the Saltbox
//!   root's) with the same values. Only then is the original copied to
//!   the backups folder and the new text written in its place, with the
//!   original's owner and mode. Otherwise nothing changes, and the check
//!   reports the file as it is.
//! - **The rewrite** edits only those sections' lines: a new `instances:`
//!   line under the key, the list's lines indented under it; comments,
//!   order and spacing elsewhere stay as they are. `rutorrent:` (an
//!   older template's misspelling) and `systemd` are left alone.
//!
//! Library-backed: the parse, the tree and both schema checks are this
//! crate's validate-config path; every file step goes through rustix on
//! handles opened without following links (`openat`, `mkdirat`,
//! `fchown`, `fchmod`, `renameat`, `fsync`;
//! <https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>), since root
//! writes in folders the Saltbox user owns: motd.yml read, checked,
//! replaced by a temporary file renamed over it (rename(2) is atomic)
//! and its folder synced, all through the Saltbox root's handle; the
//! backup made through the backups folder's. The backup's name from
//! jiff's UTC time. Why not a YAML emitter (saphyr's, serde-saphyr's):
//! it writes the whole document again and drops the comments, where the
//! rule keeps the file as written; no format-keeping YAML editor is in
//! the tree (`yaml-edit` and the like have little use). V4's schema is
//! kept in the binary: Saltbox's checkout holds only the current one.

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use sb_cli_core::config::{MAX_FILE_BYTES, yaml};

use crate::issue::{Issue, escape_controls};
use crate::parse::{self, Parse};
use crate::run::{self, FILES, File, Parsed, Settings};
use crate::schema;
use crate::tree::{self, Data, Node};

/// Where the original is copied before the rewrite, unless the caller
/// names another folder (sb's `SB_BACKUPS_DIR`, the tests').
pub const BACKUPS: &str = "/opt/saltbox/backups";

/// The backups folder when the caller names none: [`BACKUPS`], but in a
/// build for tests (this crate's own, or with its `testing` feature, as
/// sb's test build has, never a release: check.sh checks) none at all, so
/// no test can reach the host's, even one whose `SB_BACKUPS_DIR` a mutant
/// of the gate's mutation pass drops.
#[must_use]
pub fn default_backups() -> PathBuf {
    if cfg!(any(test, feature = "testing")) {
        // Empty: the backup is refused, so a test that forgets its folder
        // fails rather than writes anywhere shared.
        PathBuf::new()
    } else {
        PathBuf::from(BACKUPS)
    }
}

/// motd.yml and its schema (sb-config's list; a test checks the entry).
pub(crate) const MOTD: File = FILES[6];

/// The app sections that held a bare list in the old format.
pub(crate) const APPS: [&str; 11] = [
    "sonarr",
    "radarr",
    "lidarr",
    "readarr",
    "plex",
    "jellyfin",
    "emby",
    "sabnzbd",
    "nzbget",
    "qbittorrent",
    "rtorrent",
];

/// Saltbox's motd schema at d7eb9712, the last one with bare lists
/// (<https://github.com/saltyorg/Saltbox/blob/d7eb9712/schema/motd.schema.yml>).
const OLD_SCHEMA: &str = include_str!("../schemas/motd-d7eb9712.schema.yml");

/// What the checks decided about a motd.yml text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Not the old format (or not a file that parses): checked as it is.
    Current,
    /// The old format, but a check failed or the rewrite couldn't be
    /// made: why, for the run log. Checked as it is.
    Kept(&'static str),
    /// The old format, both checks passed: the new text.
    Migrate(String),
}

/// The plan for `text`, motd.yml's, with the current schema from
/// `settings`' Saltbox root. A file with no app section holding a list
/// is current, decided from its plain tree before the older schema is
/// parsed and checked, which cost most of the plan (the performance pass,
/// 2026-11-18: about 3 M instructions, 13% of validate-config). The
/// decision is [`plan_checked`]'s: a file it would take further has such
/// a section in the plain tree too, whose shape the secret paths don't
/// change (they only redact an issue's text). For a current file, the
/// parse the decision made comes too, for the file's check.
#[must_use]
pub(crate) fn plan(settings: &Settings, text: &str) -> (Plan, Option<Result<Parse, Vec<Issue>>>) {
    let (lists, parse) = lists_apps(text);
    if !lists {
        return (Plan::Current, Some(parse));
    }
    (plan_checked(settings, text), None)
}

/// Whether `text` parses into a tree with an app section holding a
/// non-empty list, the old format's mark: [`run::parse_and_check`]'s
/// steps without a schema, on the YAML reader's stack (`yaml::with_stack`),
/// where the tree is dropped too. A file that doesn't parse, or whose
/// reader can't start, has none, as `plan_checked` reads it. Its parse
/// comes back for the check, loaded where the caller's stack holds its
/// tree.
fn lists_apps(text: &str) -> (bool, Result<Parse, Vec<Issue>>) {
    let lists = |root: &saphyr::MarkedYamlOwned| {
        tree::build(MOTD.path, root, &|_| false).is_ok_and(|tree| !old_sections(&tree).is_empty())
    };
    let mut parse = match parse::read(MOTD.path, text) {
        Ok(parse) => parse,
        Err(issues) => return (false, Err(issues)),
    };
    let Parse { prepared, loaded } = &mut parse;
    let lists = if prepared.depth() <= yaml::SHALLOW {
        loaded
            .get_or_insert_with(|| parse::load(MOTD.path, prepared))
            .as_ref()
            .is_ok_and(lists)
    } else {
        yaml::with_stack(prepared.depth(), || {
            parse::load(MOTD.path, prepared).is_ok_and(|root| lists(&root))
        })
        .unwrap_or(false)
    };
    (lists, Ok(parse))
}

/// The plan for `text` with every check: the older schema's, and the
/// rewrite's against the current schema.
#[must_use]
fn plan_checked(settings: &Settings, text: &str) -> Plan {
    let old_rules = schema::parse("motd-d7eb9712.schema.yml", OLD_SCHEMA)
        .expect("the pinned older schema loads (a test loads it)");
    let Ok(old) = run::parse_and_check(settings, MOTD, text, Some(&old_rules)) else {
        return Plan::Current;
    };
    let Some(old_tree) = old.tree else {
        return Plan::Current;
    };
    let sections = old_sections(&old_tree);
    if sections.is_empty() {
        return Plan::Current;
    }
    if !old.report.issues.is_empty() {
        return Plan::Kept("it doesn't pass the older schema");
    }
    let Some(new_text) = rewrite(text, &old_tree, &sections) else {
        return Plan::Kept("its lists can't be rewritten in place");
    };
    let path = settings
        .root
        .join("schema")
        .join(MOTD.schema.unwrap_or_default());
    let shown = escape_controls(&path.display().to_string());
    let Ok(rules) = schema::load(&path, &shown) else {
        return Plan::Kept("the current schema doesn't load");
    };
    let Ok(new) = run::parse_and_check(settings, MOTD, &new_text, Some(&rules)) else {
        return Plan::Kept("the rewritten file can't be read");
    };
    if !new.report.issues.is_empty() {
        return Plan::Kept("the rewritten file doesn't pass the current schema");
    }
    match new.tree {
        Some(new_tree) if same_values(&old_tree, &new_tree, &sections) => Plan::Migrate(new_text),
        _ => Plan::Kept("the rewritten file doesn't hold the same values"),
    }
}

/// The app sections of `root` that hold a non-empty list.
fn old_sections(root: &Node) -> Vec<&'static str> {
    APPS.into_iter()
        .filter(|app| matches!(&root.get(app).map(|node| &node.data), Some(Data::Sequence(items)) if !items.is_empty()))
        .collect()
}

/// `text` with each of `sections` (top-level keys of `root`, the tree
/// parsed from it) wrapped as `{instances: <list>}`: a new `  instances:`
/// line under the key, and the list's lines indented under it. None when
/// a key isn't at the start of its line or its value is on the key's line
/// in a form this doesn't rewrite.
fn rewrite(text: &str, root: &Node, sections: &[&str]) -> Option<String> {
    let Data::Mapping(entries) = &root.data else {
        return None;
    };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
    // From the last section to the first, so earlier line numbers hold.
    let mut found: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (index, (key, value)) in entries.iter().enumerate() {
        if !sections.contains(&key.text.as_str()) {
            continue;
        }
        if key.column != 1 {
            return None;
        }
        let end = entries
            .get(index + 1)
            .map_or(lines.len() + 1, |(next, _)| next.line);
        found.push((key.line, value.line, value.column, end));
    }
    for (key_line, value_line, value_column, end) in found.into_iter().rev() {
        let key_at = key_line.checked_sub(1)?;
        let ending = if lines.get(key_at)?.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        if value_line == key_line {
            // A flow list (or an alias) on the key's line: the value
            // moves to an `instances:` line of its own, and any line it
            // runs on to is indented with it.
            let line = lines.get(key_at)?;
            let at = line.char_indices().nth(value_column - 1)?.0;
            let (head, rest) = line.split_at(at);
            let rest = rest.to_string();
            lines[key_at] = format!("{}{ending}  instances: {rest}", head.trim_end());
            indent(&mut lines, key_line, end - 1, 2);
        } else {
            // A block list below the key: its items at their own column
            // (the first line of the list that isn't blank or a comment),
            // which moves under a new `instances:` at two spaces, the
            // items at four or deeper.
            let column = lines
                .iter()
                .take(end - 1)
                .skip(key_line)
                .map(|line| line.trim_end_matches(['\r', '\n']))
                .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
                .map_or(0, |line| line.len() - line.trim_start_matches(' ').len());
            let by = 4_usize.saturating_sub(column).max(2);
            indent(&mut lines, key_line, end - 1, by);
            lines.insert(key_line, format!("  instances:{ending}"));
        }
    }
    Some(lines.concat())
}

/// Lines `from..to` (0-based, `to` excluded) indented by `by` spaces,
/// but for blank lines and comments at the start of a line, which may
/// belong to the next key and are valid anywhere.
fn indent(lines: &mut [String], from: usize, to: usize, by: usize) {
    let pad = " ".repeat(by);
    for line in lines.iter_mut().take(to).skip(from) {
        let bare = line.trim_end_matches(['\r', '\n']);
        if bare.trim().is_empty() || bare.starts_with('#') {
            continue;
        }
        *line = format!("{pad}{line}");
    }
}

/// Whether `new` holds `old`'s values, each of `sections` now under
/// `instances`: positions aside, each scalar's text as written too. Walked from a list on
/// the heap, so a deep file costs no stack.
fn same_values(old: &Node, new: &Node, sections: &[&str]) -> bool {
    let (Data::Mapping(old_entries), Data::Mapping(new_entries)) = (&old.data, &new.data) else {
        return false;
    };
    if old_entries.len() != new_entries.len() {
        return false;
    }
    let mut pending: Vec<(&Node, &Node)> = Vec::new();
    for ((old_key, old_value), (new_key, new_value)) in old_entries.iter().zip(new_entries) {
        if old_key.text != new_key.text {
            return false;
        }
        let new_value = if sections.contains(&old_key.text.as_str()) {
            match &new_value.data {
                Data::Mapping(inner) if inner.len() == 1 => match inner.first() {
                    Some((key, list)) if key.text == "instances" => list,
                    _ => return false,
                },
                _ => return false,
            }
        } else {
            new_value
        };
        pending.push((old_value, new_value));
    }
    while let Some((a, b)) = pending.pop() {
        match (&a.data, &b.data) {
            (Data::Scalar(x), Data::Scalar(y)) if x == y && a.source == b.source => {}
            (Data::Sequence(x), Data::Sequence(y)) if x.len() == y.len() => {
                pending.extend(x.iter().zip(y));
            }
            (Data::Mapping(x), Data::Mapping(y)) if x.len() == y.len() => {
                for ((xk, xv), (yk, yv)) in x.iter().zip(y) {
                    if xk.text != yk.text {
                        return false;
                    }
                    pending.push((xv, yv));
                }
            }
            _ => return false,
        }
    }
    true
}

/// A migration done: motd.yml replaced and its original backed up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Migrated {
    /// The original's copy.
    pub(crate) backup: PathBuf,
    /// Why the Saltbox root's folder couldn't be synced after the rename:
    /// the new file is in place, but may not survive a crash.
    pub(crate) unsynced: Option<String>,
}

/// motd.yml under `settings`' root migrated when its [`plan`] says so:
/// the original copied into `backups`, then the new text written in its
/// place atomically, with the original's owner and mode. [`Migrated`]
/// when it was migrated; none when there is no file, it isn't a regular
/// file, or the plan keeps it (the reason logged). A file in the current
/// format leaves its text and parse in `parsed`, for its check.
///
/// # Errors
///
/// The text shown when the file was to be migrated and the backup or the
/// write failed, or the file changed meanwhile; the original is then
/// unchanged.
pub(crate) fn motd(
    settings: &Settings,
    backups: &Path,
    parsed: &mut Option<Parsed>,
) -> Result<Option<Migrated>, String> {
    let stamp = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    motd_stamped(settings, backups, &stamp, parsed)
}

/// [`motd`] with the backup's stamp given (the tests').
fn motd_stamped(
    settings: &Settings,
    backups: &Path,
    stamp: &str,
    parsed: &mut Option<Parsed>,
) -> Result<Option<Migrated>, String> {
    motd_synced(settings, backups, stamp, parsed, |root| {
        Ok(rustix::fs::fsync(root)?)
    })
}

/// [`motd_stamped`] with the Saltbox root's folder synced by `sync` after
/// the rename (the tests' failing one).
fn motd_synced(
    settings: &Settings,
    backups: &Path,
    stamp: &str,
    parsed: &mut Option<Parsed>,
    sync: impl FnOnce(&OwnedFd) -> std::io::Result<()>,
) -> Result<Option<Migrated>, String> {
    // The Saltbox root as one handle, not followed through a link: every
    // step on motd.yml goes through it, so the folder can't be swapped
    // for a link meanwhile (its parent may be the Saltbox user's).
    // In a build for tests, never the host's checkout, which a mutant of
    // the gate's mutation pass dropping `SB_SALTBOX_DIR` would point at.
    if cfg!(any(test, feature = "testing")) && settings.root.starts_with("/srv") {
        tracing::warn!("motd.yml not migrated: a test build doesn't write under /srv");
        return Ok(None);
    }
    let Ok(root) = open_folder(&settings.root) else {
        return Ok(None);
    };
    let Some(original) = Original::read(&root) else {
        return Ok(None);
    };
    let new_text = match plan(settings, &original.text) {
        (Plan::Current, current) => {
            *parsed = current.map(|parse| Parsed {
                text: original.text,
                parse,
            });
            return Ok(None);
        }
        (Plan::Kept(why), _) => {
            tracing::info!(why, "motd.yml in the older format, not migrated");
            return Ok(None);
        }
        (Plan::Migrate(new_text), _) => new_text,
    };
    let path = settings.root.join(MOTD.path);
    // The rewrite's bytes against the limit motd.yml is read with (its
    // check, motd, `Original::read`): over it, every later read would
    // refuse the file. Nothing is backed up or written.
    if new_text.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{}: the migrated file would be bigger than {MAX_FILE_BYTES} bytes, the most sb reads",
            escape_controls(&path.display().to_string())
        ));
    }
    let backup = back_up(&original, backups, stamp)?;
    write(&root, &new_text, &original, stamp)
        .map_err(|err| format!("{}: {err}", escape_controls(&path.display().to_string())))?;
    tracing::info!(backup = %backup.display(), "motd.yml migrated to the current format");
    // The rename is done: a failed sync of the folder is reported as
    // that, not as a file left unmigrated.
    let unsynced = sync(&root).err().map(|err| {
        tracing::warn!(error = %err, "motd.yml's folder not synced after the migration");
        format!(
            "{}: {err}",
            escape_controls(&settings.root.display().to_string())
        )
    });
    Ok(Some(Migrated { backup, unsynced }))
}

/// motd.yml as it was read: its text, owner and mode, and what tells
/// whether it has changed since.
struct Original {
    text: String,
    owner: (u32, u32),
    /// The permission bits alone: no set-id or sticky bit is carried.
    mode: u32,
    seen: (u64, u64, i64, i64, u64),
}

impl Original {
    /// motd.yml in `root` opened once without following a link, checked
    /// to be a regular file with one name (a hard link could be any file
    /// on the filesystem) through that handle, and read from it up to
    /// cli-core's 1 MiB; none for anything else (the check reports it).
    fn read(root: &OwnedFd) -> Option<Self> {
        let fd = rustix::fs::openat(
            root,
            MOTD.path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .ok()?;
        let stat = rustix::fs::fstat(&fd).ok()?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
            tracing::info!("motd.yml not migrated: not a regular file with one name");
            return None;
        }
        let mut bytes = Vec::new();
        let cap = u64::try_from(MAX_FILE_BYTES).unwrap_or(u64::MAX);
        fs::File::from(fd)
            .take(cap.saturating_add(1))
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_FILE_BYTES {
            return None;
        }
        Some(Self {
            text: String::from_utf8(bytes).ok()?,
            owner: (stat.st_uid, stat.st_gid),
            mode: stat.st_mode & 0o777,
            seen: seen(&stat),
        })
    }

    /// Whether motd.yml in `root` is still the file read: the same inode,
    /// size and modification time, not followed through a link.
    fn unchanged(&self, root: &OwnedFd) -> bool {
        rustix::fs::statat(root, MOTD.path, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|stat| seen(&stat) == self.seen)
    }
}

/// What tells a file apart from its next version: device, inode, size
/// and modification time.
fn seen(stat: &rustix::fs::Stat) -> (u64, u64, i64, i64, u64) {
    (
        stat.st_dev,
        stat.st_ino,
        stat.st_size,
        stat.st_mtime,
        stat.st_mtime_nsec,
    )
}

/// The original's text copied to `<backups>/motd.yml.<stamp>`, with its
/// owner and mode, through a handle on the folder ([`backups_folder`]): a
/// new file (`O_EXCL`, never through a link), removed again if any part
/// of the copy fails, then the file and the folder synced
/// (<https://doc.rust-lang.org/std/fs/struct.File.html#method.sync_all>).
fn back_up(original: &Original, backups: &Path, stamp: &str) -> Result<PathBuf, String> {
    let shown = |path: &Path| escape_controls(&path.display().to_string());
    let folder = backups_folder(backups, original.owner)
        .map_err(|err| format!("{}: {err}", shown(backups)))?;
    let name = format!("motd.yml.{stamp}");
    let backup = backups.join(&name);
    let failed = |err: std::io::Error| format!("{}: {err}", shown(&backup));
    let fd = rustix::fs::openat(
        &folder,
        name.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(original.mode),
    )
    .map_err(|errno| failed(errno.into()))?;
    let mut file = fs::File::from(fd);
    let copied = file
        .write_all(original.text.as_bytes())
        .and_then(|()| {
            std::os::unix::fs::fchown(&file, Some(original.owner.0), Some(original.owner.1))
        })
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(original.mode)))
        .and_then(|()| file.sync_all());
    if let Err(err) = copied {
        let _ = rustix::fs::unlinkat(&folder, name.as_str(), AtFlags::empty());
        return Err(failed(err));
    }
    fs::File::from(folder).sync_all().map_err(failed)?;
    Ok(backup)
}

/// `folder` opened with no link anywhere on its path (openat2's
/// `RESOLVE_NO_SYMLINKS`, Linux 5.6, below every supported Ubuntu;
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat2.html>): `O_NOFOLLOW`
/// guards only the last part, and the Saltbox user may own a folder above
/// it. A link is ELOOP.
pub(crate) fn open_folder(folder: &Path) -> rustix::io::Result<OwnedFd> {
    rustix::fs::openat2(
        rustix::fs::CWD,
        folder,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
}

/// Whether the folder `fd` holds nothing but `.` and `..`.
fn empty(fd: &OwnedFd) -> std::io::Result<bool> {
    for entry in rustix::fs::Dir::read_from(fd)? {
        let name = entry?.file_name().to_bytes().to_vec();
        if name != b"." && name != b".." {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The backups folder, opened without following a link, as a handle the
/// backup is made in.
/// - Missing: its parents made as root's (0755), then the folder itself,
///   each through its parent's handle; the folder given motd.yml's owner
///   and 0755 through its own handle.
/// - There: it must be a folder (a link isn't followed), owned by root or
///   by motd.yml's owner, and writable by no one else.
///
/// Why not std's `DirBuilder::recursive`: it doesn't say which folders it
/// made, so the new one can't be given its owner, and it follows a linked
/// ancestor; why not paths: a folder swapped for a link between the check
/// and the use would be followed, by root.
fn backups_folder(folder: &Path, owner: (u32, u32)) -> std::io::Result<OwnedFd> {
    let dir = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match open_folder(folder) {
        Ok(fd) => {
            let stat = rustix::fs::fstat(&fd)?;
            let others = stat.st_mode & 0o022 != 0;
            if !(stat.st_uid == 0 || stat.st_uid == owner.0) || others {
                return Err(std::io::Error::other(
                    "not owned by root or motd.yml's owner, or writable by others; not used",
                ));
            }
            Ok(fd)
        }
        Err(Errno::NOENT) => {
            let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
                return Err(std::io::Error::other("no parent folder"));
            };
            let parent = parent_folder(parent)?;
            // One made by someone else meanwhile isn't used.
            rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(0o755))?;
            let fd = rustix::fs::openat(&parent, name, dir, Mode::empty())?;
            let stat = rustix::fs::fstat(&fd)?;
            // Still the empty folder just made, not one renamed into its
            // place (its link count says nothing on btrfs).
            if stat.st_uid != rustix::process::geteuid().as_raw() || !empty(&fd)? {
                return Err(std::io::Error::other(
                    "made by someone else meanwhile; not used",
                ));
            }
            rustix::fs::fchown(
                &fd,
                Some(rustix::process::Uid::from_raw(owner.0)),
                Some(rustix::process::Gid::from_raw(owner.1)),
            )?;
            // The process's umask may have taken bits off 0755.
            rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o755))?;
            Ok(fd)
        }
        Err(Errno::LOOP | Errno::NOTDIR) => Err(std::io::Error::other(
            "a link or not a folder, or a link on its path; not followed",
        )),
        Err(errno) => Err(errno.into()),
    }
}

/// `folder` opened, made first (with any missing parent) as root's,
/// 0755, through each parent's handle when it is missing.
fn parent_folder(folder: &Path) -> std::io::Result<OwnedFd> {
    match open_folder(folder) {
        Err(Errno::NOENT) => {
            let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
                return Err(std::io::Error::other("no parent folder"));
            };
            made_parent(&parent_folder(parent)?, name)
        }
        opened => Ok(opened?),
    }
}

/// `name` in `parent` made as root's, 0755, and opened without following
/// a link. One made by someone else meanwhile (`EEXIST`) is opened with
/// its mode kept, as a parent found there is: root doesn't widen it.
fn made_parent(parent: &OwnedFd, name: &std::ffi::OsStr) -> std::io::Result<OwnedFd> {
    let dir = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    let made = match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o755)) {
        Ok(()) => true,
        Err(Errno::EXIST) => false,
        Err(errno) => return Err(errno.into()),
    };
    let fd = rustix::fs::openat(parent, name, dir, Mode::empty())?;
    if made && rustix::fs::fstat(&fd)?.st_uid == rustix::process::geteuid().as_raw() {
        // The process's umask may have taken bits off 0755; only widen a
        // directory this user still owns (not one swapped in meanwhile).
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o755))?;
    }
    Ok(fd)
}

/// `text` written over motd.yml in `root` atomically: a new temporary
/// file beside it (`O_EXCL`, never through a link), given the original's
/// owner and mode and synced, renamed over it only if it is still the
/// file read; the temporary file removed on any failure. The caller
/// syncs the folder. Why not tempfile's `NamedTempFile`: it works by path, where
/// root must stay on the folder's handle (the Saltbox user may own its
/// parent), and it has no constructor for a folder handle.
fn write(root: &OwnedFd, text: &str, original: &Original, stamp: &str) -> std::io::Result<()> {
    let temporary = format!(".{}.{}.{stamp}.sb-tmp", MOTD.path, std::process::id());
    let fd = rustix::fs::openat(
        root,
        temporary.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let mut file = fs::File::from(fd);
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| {
            std::os::unix::fs::fchown(&file, Some(original.owner.0), Some(original.owner.1))
        })
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(original.mode)))
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            if original.unchanged(root) {
                Ok(())
            } else {
                Err(std::io::Error::other(
                    "changed while it was checked; not migrated",
                ))
            }
        })
        .and_then(|()| {
            Ok(rustix::fs::renameat(
                root,
                temporary.as_str(),
                root,
                MOTD.path,
            )?)
        });
    if let Err(err) = written {
        let _ = rustix::fs::unlinkat(root, temporary.as_str(), AtFlags::empty());
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
