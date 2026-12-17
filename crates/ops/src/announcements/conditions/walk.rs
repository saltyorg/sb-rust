//! Where a condition's paths start, and the pattern walk (the
//! announcement-conditions spec, "Paths and patterns" and "Deciding an
//! entry"): `{appdata}` as the role resolver answers it, once per run,
//! and `folder_match`/`file_match` matched one component at a time.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_config::roles::{Resolver, Roles};

use super::Verdict;
use crate::{Checkout, Checkouts};

/// Directory entries a pattern condition reads at most (the spec's
/// "Limits"). Past it, a pattern with no match is unknown.
pub const MAX_ENTRIES: usize = 10_000;

/// Directory entries all of a run's pattern conditions read together at
/// most (the spec's "Limits"). Past it, a pattern with no match is
/// unknown.
pub const MAX_RUN_ENTRIES: usize = 100_000;

/// What one run's conditions share: the role resolver for the Saltbox
/// root, which reads its inputs at most once, when a condition first
/// needs them, and the directory entries the run's patterns may still
/// read.
#[derive(Debug)]
pub struct Context {
    checkouts: Checkouts,
    resolver: Resolver,
    appdata: OnceCell<Result<PathBuf, Rc<str>>>,
    /// Each checkout's roles, as its entries see them: Saltbox's, and
    /// Sandbox's then Saltbox's.
    roles: [OnceCell<Roles>; 2],
    /// Each checkout's roles' answers, by role.
    located: [RefCell<HashMap<String, Resolved>>; 2],
    /// Each checkout's decided entries' descriptions, by date and title
    /// (the key `update` tells entries apart by): what `preview`'s
    /// condition line says, so it names the decision that showed it.
    described: [RefCell<HashMap<(String, String), String>>; 2],
    /// The `variable` names whose unknown answer is logged already: once
    /// per name and run, as the other answers' reasons are.
    variables: RefCell<std::collections::HashSet<String>>,
    pub(super) entries: Cell<usize>,
}

impl Context {
    /// The context for `checkouts`' Saltbox root and checkouts; nothing is
    /// read yet.
    #[must_use]
    pub fn new(checkouts: &Checkouts) -> Self {
        Self {
            checkouts: checkouts.clone(),
            resolver: Resolver::new(checkouts.root()),
            appdata: OnceCell::new(),
            roles: [OnceCell::new(), OnceCell::new()],
            located: [RefCell::default(), RefCell::default()],
            described: [RefCell::default(), RefCell::default()],
            variables: RefCell::default(),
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

    /// `{appdata}`: `server_appdata_path` as the role resolver answers it
    /// (the spec's "Placeholders"), or `None` when it's unknown, with the
    /// reason logged once (the resolver's reasons quote no value).
    pub(crate) fn appdata(&self) -> Option<&Path> {
        self.appdata_answer().as_deref().ok()
    }

    /// `server_appdata_path` as the role resolver answers it, or the
    /// reason it's unknown, logged once.
    pub(crate) fn appdata_answer(&self) -> &Result<PathBuf, Rc<str>> {
        self.appdata.get_or_init(|| {
            self.resolver.appdata().inspect_err(|reason| {
                tracing::info!(
                    reason = %reason,
                    "announcement conditions: {{appdata}} unknown"
                );
            })
        })
    }

    /// `variable: <key>` (the spec's D37): holds when `localhost.yml`
    /// sets `key` at its top level, fails when it doesn't, and is unknown
    /// when sb can't tell, with the reason logged once per name (reasons
    /// quote no value, only keys).
    pub(crate) fn variable(&self, key: &str) -> Verdict {
        match self.resolver.sets(key) {
            Ok(true) => Verdict::Holds,
            Ok(false) => Verdict::Fails,
            Err(reason) => {
                if self.variables.borrow_mut().insert(key.to_string()) {
                    tracing::info!(
                        variable = key,
                        reason = %reason,
                        "announcement conditions: variable unknown"
                    );
                }
                Verdict::Unknown
            }
        }
    }

    /// `{role:<role>}` for an entry of `repo`'s file: each configured
    /// instance's location (`_paths_location`, the spec's "Placeholders"),
    /// `None` for one the resolver can't tell, or one `None` when it can't
    /// tell the instances ([`Context::resolved`]).
    pub(crate) fn role(&self, repo: Checkout, role: &str) -> Starts {
        match self.resolved(repo, role) {
            Ok(instances) => instances
                .iter()
                .map(|(_, location)| location.as_ref().ok().cloned())
                .collect(),
            Err(_) => Rc::from([None]),
        }
    }

    /// Role `role`'s configured instances, as an entry of `repo`'s file
    /// sees them, each with its location or the reason it's unknown; or
    /// the reason the instances are unknown. Each reason is logged once
    /// per run and checkout (reasons quote no value; instance names are
    /// logged, as the spec's Never list allows); answers are kept for the
    /// run.
    pub(crate) fn resolved(&self, repo: Checkout, role: &str) -> Resolved {
        let slot = slot(repo);
        if let Some(found) = self.located[slot].borrow().get(role) {
            return found.clone();
        }
        let roles = self.roles[slot].get_or_init(|| {
            let saltbox = self.checkouts.path(Checkout::Saltbox);
            match repo {
                Checkout::Saltbox => Roles::saltbox(saltbox),
                Checkout::Sandbox => {
                    Roles::sandbox(self.checkouts.path(Checkout::Sandbox), saltbox)
                }
            }
        });
        let logged = |instance: Option<&str>, reason: Rc<str>| {
            tracing::info!(
                repo = repo.name(),
                role,
                instance,
                reason = &*reason,
                "announcement conditions: role unknown"
            );
            reason
        };
        let found: Resolved = match self.resolver.instances(roles, role) {
            Ok(instances) => Ok(instances
                .into_iter()
                .map(|instance| {
                    let location = self
                        .resolver
                        .location(roles, role, &instance)
                        .map_err(|reason| logged(Some(&instance), reason));
                    (instance, location)
                })
                .collect()),
            Err(reason) => Err(logged(None, reason)),
        };
        self.located[slot]
            .borrow_mut()
            .insert(role.to_string(), found.clone());
        found
    }
}

impl Context {
    /// Keep `text`, the decision of `repo`'s entry `date`/`title`.
    pub(crate) fn describe(&self, repo: Checkout, date: &str, title: &str, text: String) {
        self.described[slot(repo)]
            .borrow_mut()
            .insert((date.to_string(), title.to_string()), text);
    }

    /// The decision kept for `repo`'s entry `date`/`title`, if it was
    /// decided in this run.
    pub(crate) fn described(&self, repo: Checkout, date: &str, title: &str) -> Option<String> {
        self.described[slot(repo)]
            .borrow()
            .get(&(date.to_string(), title.to_string()))
            .cloned()
    }
}

/// Where a path starts in a run: one start per instance, `None` for one
/// sb can't tell.
pub(crate) type Starts = Rc<[Option<PathBuf>]>;

/// A role's configured instances, each with its location or the reason
/// it's unknown; or the reason the instances are unknown.
pub(crate) type Resolved = Result<Rc<[(String, Result<PathBuf, Rc<str>>)]>, Rc<str>>;

/// `repo`'s place in [`Context`]'s per-checkout arrays.
const fn slot(repo: Checkout) -> usize {
    match repo {
        Checkout::Saltbox => 0,
        Checkout::Sandbox => 1,
    }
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
        if self.budget == 0 {
            self.unknown = true;
            return None;
        }
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(err) if gone(&err) => return None,
            Err(_) => {
                self.unknown = true;
                return None;
            }
        };
        let regex = self.regex_at(index)?;
        // Sorted after filtering, so the same tree gives the same match and
        // record without sorting non-matching entries.
        let names = self.matching_names(entries, &regex);
        for name in names {
            if let Some(found) = self.visit(path.join(&name), index + 1) {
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

    /// The entries in `entries` matching `regex`, sorted, with every read
    /// entry counted against the budget. Past the budget the rest are left
    /// unread, and no other directory is opened: unknown.
    fn matching_names(
        &mut self,
        entries: std::fs::ReadDir,
        regex: &regex::bytes::Regex,
    ) -> Vec<OsString> {
        let mut names = Vec::new();
        for entry in entries {
            if self.budget == 0 {
                self.unknown = true;
                break;
            }
            self.budget -= 1;
            match entry {
                Ok(entry) => {
                    let name = entry.file_name();
                    if regex.is_match(name.as_bytes()) {
                        names.push(name);
                    }
                }
                Err(_) => self.unknown = true,
            }
        }
        names.sort();
        names
    }
}
