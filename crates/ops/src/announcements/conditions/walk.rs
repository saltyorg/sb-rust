//! Where a condition's paths start, and the pattern walk (the
//! announcement-conditions spec, "Paths and patterns" and "Deciding an
//! entry"): `{appdata}` read strictly from the inventory once per run,
//! and `folder_match`/`file_match` matched one component at a time.

use std::cell::{Cell, OnceCell};
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use saphyr::{MarkedYamlOwned, YamlDataOwned};
use sb_cli_core::config::yaml;
use sb_config::parse;

use super::Verdict;
use crate::announcements::{get, untagged};

/// Directory entries a pattern condition reads at most (the spec's
/// "Limits"). Past it, a pattern with no match is unknown.
pub const MAX_ENTRIES: usize = 10_000;

/// Directory entries all of a run's pattern conditions read together at
/// most (the spec's "Limits"). Past it, a pattern with no match is
/// unknown.
pub const MAX_RUN_ENTRIES: usize = 100_000;

/// What one run's conditions share: the Saltbox root's inventory, read
/// at most once, when a condition first needs `{appdata}`, and the
/// directory entries the run's patterns may still read.
#[derive(Debug)]
pub struct Context {
    inventory: PathBuf,
    appdata: OnceCell<Option<PathBuf>>,
    pub(super) entries: Cell<usize>,
}

impl Context {
    /// The context for the Saltbox root `root`; nothing is read yet.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            inventory: sb_cli_core::config::inventory_path(root),
            appdata: OnceCell::new(),
            entries: Cell::new(MAX_RUN_ENTRIES),
        }
    }

    /// The entries the run's patterns may still read.
    pub(super) fn remaining(&self) -> usize {
        self.entries.get()
    }

    /// `read` entries read by a pattern.
    pub(super) fn spend(&self, read: usize) {
        self.entries.set(self.entries.get().saturating_sub(read));
    }

    /// `{appdata}`: `server_appdata_path`, or `/opt` when the inventory
    /// doesn't set it; `None` when sb can't read it exactly.
    pub(crate) fn appdata(&self) -> Option<&Path> {
        self.appdata
            .get_or_init(|| {
                read_appdata(&self.inventory)
                    .inspect_err(|reason| {
                        tracing::info!(reason, "announcement conditions: {{appdata}} unknown");
                    })
                    .ok()
            })
            .as_deref()
    }
}

/// `server_appdata_path` from `inventory`, read as the spec's "Inputs"
/// have it: through ADR-022's pre-pass and loader (so a duplicate key, or
/// what Ansible's loader refuses, is unknown), `/opt` when the file or
/// the key is missing, and otherwise only a value that is an absolute
/// path with no template: a quoted scalar, or a plain one starting with
/// `/` (which YAML 1.1 reads as nothing but a string), untagged or
/// `!unsafe`. Cleaned with `Path::components`, as cli-core's reader does.
/// Why not cli-core's `appdata_path` or `inventory_appdata`: the first
/// falls back to `/opt` for a value it can't use, and the second can't
/// tell a value that isn't a string from a missing key, where a condition
/// must answer unknown. The reason is
/// logged, never the value (ops spec, "Announcement run-log record").
fn read_appdata(inventory: &Path) -> Result<PathBuf, &'static str> {
    const FILE: &str = "localhost.yml";
    let text = match sb_cli_core::config::read_inventory(inventory) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(PathBuf::from("/opt")),
        Err(_) => return Err("the inventory can't be read"),
    };
    let prepared =
        parse::prepare(FILE, &text).map_err(|_| "the inventory isn't YAML Ansible accepts")?;
    yaml::with_stack(prepared.depth(), || {
        let root =
            parse::load(FILE, &prepared).map_err(|_| "the inventory isn't YAML Ansible accepts")?;
        appdata_value(&root)
    })
    .unwrap_or(Err("the inventory's reader couldn't start"))
}

/// The root's `server_appdata_path`, when it is one sb can use.
fn appdata_value(root: &MarkedYamlOwned) -> Result<PathBuf, &'static str> {
    let Some(node) = get(root, "server_appdata_path") else {
        return Ok(PathBuf::from("/opt"));
    };
    let YamlDataOwned::Representation(text, _, tag) = &untagged(node).data else {
        return Err("server_appdata_path isn't a string");
    };
    if tag.as_ref().is_some_and(|tag| tag.suffix != "unsafe") {
        return Err("server_appdata_path has a tag");
    }
    if ["{{", "{%", "{#"].iter().any(|open| text.contains(open)) {
        return Err("server_appdata_path is a template");
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err("server_appdata_path isn't an absolute path string");
    }
    Ok(path.components().collect())
}

/// Whether `path` is a directory (`directory`) or something else, inside
/// a walk: as [`super::kind_at`], except that a path under a file fails,
/// since a parent that isn't a directory doesn't exist for the pattern
/// (the spec's "a parent that doesn't exist: fails, for that branch").
fn kind_in_walk(path: &Path, directory: bool) -> Verdict {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() == directory => Verdict::Holds,
        Ok(_) => Verdict::Fails,
        Err(err) if gone(&err) => Verdict::Fails,
        Err(_) => Verdict::Unknown,
    }
}

/// An error that means the path isn't there: missing, or under a file.
fn gone(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// One pattern's walk from its start: its components, which of them a
/// regex matches (compiled when the walk first reaches it) and which are
/// joined as they are, the kind wanted at the end, the entries it may
/// still read, and whether anything could not be checked. Why not
/// walkdir (in the tree through a dependency): it lists every directory
/// it enters, and reads a whole directory before sorting it, so it can
/// neither stop at the entry budget nor join a literal component through
/// a directory that can be entered but not listed; `std::fs::read_dir`
/// per regex component does both.
pub(super) struct Walk<'p> {
    components: &'p [String],
    regex: &'p [bool],
    compiled: Vec<Option<regex::bytes::Regex>>,
    directory: bool,
    budget: usize,
    unknown: bool,
}

impl<'p> Walk<'p> {
    /// A walk of `components` (`regex` saying which a regex matches) for
    /// a directory or something else, reading at most `budget` entries.
    pub(super) fn new(
        components: &'p [String],
        regex: &'p [bool],
        directory: bool,
        budget: usize,
    ) -> Self {
        Self {
            components,
            regex,
            compiled: vec![None; components.len()],
            directory,
            budget,
            unknown: false,
        }
    }

    /// The entries it may still read.
    pub(super) fn budget(&self) -> usize {
        self.budget
    }

    /// The first match under `start`, and the verdict: holds at a match;
    /// else unknown when a directory couldn't be read or the budget ran
    /// out; else fails.
    pub(super) fn run(&mut self, start: PathBuf) -> (Verdict, Option<PathBuf>) {
        match self.visit(start, 0) {
            Some(found) => (Verdict::Holds, Some(found)),
            None if self.unknown => (Verdict::Unknown, None),
            None => (Verdict::Fails, None),
        }
    }

    /// The first match at `path`, whose components before `index` are
    /// matched already. A run of literal components is joined in one
    /// step, so recursion goes one level per regex component.
    fn visit(&mut self, mut path: PathBuf, mut index: usize) -> Option<PathBuf> {
        while let Some(component) = self.components.get(index)
            && self.regex.get(index) == Some(&false)
        {
            path.push(component);
            index += 1;
        }
        if index == self.components.len() {
            return match kind_in_walk(&path, self.directory) {
                Verdict::Holds => Some(path),
                Verdict::Fails => None,
                Verdict::Unknown => {
                    self.unknown = true;
                    None
                }
            };
        }
        let regex = self.regex_at(index)?;
        // Sorted, so the same tree gives the same match and record.
        let names = self.names(&path)?;
        for name in names {
            if regex.is_match(name.as_bytes())
                && let Some(found) = self.visit(path.join(&name), index + 1)
            {
                return Some(found);
            }
        }
        None
    }

    /// The regex for the component at `index`, compiled the first time
    /// the walk reaches it; none (unknown) if it no longer compiles.
    fn regex_at(&mut self, index: usize) -> Option<regex::bytes::Regex> {
        let slot = self.compiled.get_mut(index)?;
        if slot.is_none() {
            *slot = super::parse(self.components.get(index)?)
                .ok()
                .and_then(|hir| super::build(hir).ok());
        }
        let found = slot.clone();
        if found.is_none() {
            self.unknown = true;
        }
        found
    }

    /// `path`'s entries, sorted, each counted against the budget; none
    /// when it isn't a directory (that branch fails) or can't be read
    /// (unknown). Past the budget the rest are left unread, and no other
    /// directory is opened: unknown.
    fn names(&mut self, path: &Path) -> Option<Vec<OsString>> {
        if self.budget == 0 {
            self.unknown = true;
            return None;
        }
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(err) if gone(&err) => return None,
            Err(_) => {
                self.unknown = true;
                return None;
            }
        };
        let mut names = Vec::new();
        for entry in entries {
            if self.budget == 0 {
                self.unknown = true;
                break;
            }
            self.budget -= 1;
            match entry {
                Ok(entry) => names.push(entry.file_name()),
                Err(_) => self.unknown = true,
            }
        }
        names.sort();
        Some(names)
    }
}
