//! The tag cache (ansible spec, "The tag cache"; module build M32):
//! sb-go's `cache.json` at the Saltbox root, one entry per repository
//! keyed by its absolute path, `{"<path>": {"commit": "<sha>", "tags":
//! [...]}}`. An entry is valid for its repository's HEAD commit; a stale,
//! missing or empty one is rebuilt from `ansible-playbook --list-tags`
//! inside a term-ui step, and the whole file written atomically, 0644.

use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;

use regex::Regex;
use rustix::fs::{AtFlags, Mode, OFlags};
use sb_cli_core::exit::Exit;
use sb_exec::Cmd;
use sb_term_ui::{DisplayText, Labels, Runner, Step};
use serde::Deserialize as _;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{Ansible, Kind, Repo};

/// The cache's file name at the Saltbox root (sb-go layout; Saltbox's
/// `.gitignore` lists it).
pub const FILE: &str = "cache.json";

/// How the Saltbox root is opened for the write: a directory only, its
/// path followed.
const ROOT_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// How the write's temporary file is made: new, never through a link.
const CREATE_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// `--list-tags`' line (sb-go ansible/ansible.go, `PrepareAnsibleListTags`):
/// the first `TASK TAGS: [...]`.
static TASK_TAGS: LazyLock<Regex> = LazyLock::new(|| {
    // A literal pattern: it compiles (regex's own example:
    // <https://docs.rs/regex/1.13.1/regex/#avoid-re-compiling-regexes-especially-in-a-loop>).
    Regex::new(r"TASK TAGS:\s*\[(.*?)]").expect("a valid pattern")
});

/// One repository's entry, as sb-go writes it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RepoTags {
    /// The HEAD commit the tags were listed at.
    pub commit: String,
    /// The tags, in Ansible's order.
    pub tags: Vec<String>,
}

/// A repository's tags and whether they came from the cache (`sb list`'s
/// `tags listed` run-log record).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The tags, in Ansible's order.
    pub tags: Vec<String>,
    /// Whether they came from the file (no listing ran).
    pub cached: bool,
}

/// Why a repository's tags couldn't be had.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// Its HEAD commit couldn't be read (repo's `head`).
    #[error(transparent)]
    Head(#[from] sb_repo::RepoError),
    /// The rebuild's step failed; it has shown why (a quiet exit).
    #[error("updating the tags cache failed")]
    Step(#[source] Exit),
}

/// Why a listing or a write failed, shown by the rebuild's step.
#[derive(Debug, thiserror::Error)]
enum RebuildError {
    /// `ansible-playbook --list-tags` printed no `TASK TAGS:` line.
    #[error(
        "error: 'TASK TAGS:' not found in the ansible-playbook output. Please make sure '{0}' is formatted correctly"
    )]
    NoTaskTags(String),
    /// The file couldn't be written.
    #[error("could not write the tags cache {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        cause: std::io::Error,
    },
}

/// The cache file's entries, every one kept as read, so an entry sb
/// doesn't own (an old appdata root's) is written back as it was. Not
/// `Clone`: two copies each recording a repository would each write the
/// whole file, the last dropping the other's entry.
#[derive(Debug, PartialEq)]
pub struct TagCache {
    path: PathBuf,
    entries: BTreeMap<String, Value>,
}

impl TagCache {
    /// The cache at the Saltbox `root`, read only: no child runs
    /// (completion's reader, within sb's startup budget). A missing file
    /// is empty; an unreadable or corrupt one is empty too, logged, and
    /// written over at the next rebuild (spec, difference 10). The read is
    /// cli-core's `read_small`: a regular file of at most 1 MiB in UTF-8,
    /// opened without blocking.
    #[must_use]
    pub fn load(root: &Path) -> Self {
        let path = root.join(FILE);
        let entries = match sb_cli_core::config::read_small(&path) {
            Ok(None) => BTreeMap::new(),
            Ok(Some(text)) => serde_json::from_str(&text).unwrap_or_else(|err| {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "tags cache is corrupt; treated as empty, rebuilt and written over"
                );
                BTreeMap::new()
            }),
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "tags cache is unreadable; treated as empty, rebuilt and written over"
                );
                BTreeMap::new()
            }
        };
        Self { path, entries }
    }

    /// The file it reads and writes.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `repo`'s entry, if there is one of sb-go's shape.
    /// Deserializes directly from `&Value` (`serde_json`'s `Deserializer for &Value`,
    /// <https://docs.rs/serde_json/1.0.157/serde_json/enum.Value.html#impl-Deserializer%3C%27de%3E-for-%26%27de+Value>)
    /// without cloning the underlying JSON tree.
    #[must_use]
    pub fn entry(&self, repo: &Repo) -> Option<RepoTags> {
        let value = self.entries.get(&key(repo))?;
        RepoTags::deserialize(value).ok()
    }

    /// The strings in `repo`'s entry's `tags`, whatever its commit, any
    /// other value skipped (sb-go `cmd/tag_completion.go`,
    /// `cachedTagStrings`): completion's read, which offers the last tags
    /// written and runs no listing (completion spec, Tab completion).
    #[must_use]
    pub fn cached_tags(&self, repo: &Repo) -> Vec<String> {
        self.entries
            .get(&key(repo))
            .and_then(|entry| entry.get("tags"))
            .and_then(Value::as_array)
            .map_or_default(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
    }

    /// `repo`'s cached tags if they are valid for `head`: the entry exists,
    /// its tags aren't empty and its commit is `head` (spec, "Valid";
    /// invalidated by commit only, sb-go e8e7341).
    #[must_use]
    pub fn fresh(&self, repo: &Repo, head: &str) -> Option<Vec<String>> {
        self.entry(repo)
            .filter(|entry| entry.commit == head && !entry.tags.is_empty())
            .map(|entry| entry.tags)
    }

    /// `repo`'s tags: from the cache when valid for its checkout's HEAD,
    /// else rebuilt in a sub-step of `parent` labelled `Updating <Repo>
    /// tags cache` and written (spec, `tags(repo, step)`). `checkout` is
    /// sb-repo's handle on the same directory; `repo` is Saltbox or
    /// Sandbox (`saltbox_mod` is never cached: list it with
    /// [`Ansible::list_tags`]).
    ///
    /// # Errors
    ///
    /// [`CacheError::Head`] when the HEAD commit can't be read;
    /// [`CacheError::Step`] when the rebuild's step failed (it shows why).
    pub async fn tags(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        checkout: &sb_repo::Repo,
        parent: &mut Step,
    ) -> Result<Listed, CacheError> {
        let head = match self.lookup(repo, checkout, &parent.token()).await? {
            Lookup::Fresh(tags) => return Ok(Listed { tags, cached: true }),
            Lookup::Stale(head) => head,
        };
        let tags = self.rebuild(ansible, repo, head, parent).await?;
        Ok(Listed {
            tags,
            cached: false,
        })
    }

    /// [`TagCache::tags`] for a command with no parent step (`install`,
    /// `list`: sb-go has none there): a rebuild is a top-level step of
    /// `runner`, which starts at the first one, so a valid cache prints
    /// nothing (sb-go's texts; spec, difference 9). The step is
    /// transient when `runner` is ([`LazyRunner::transient`]).
    ///
    /// # Errors
    ///
    /// As [`TagCache::tags`].
    pub async fn tags_on<F: FnOnce() -> Runner>(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        checkout: &sb_repo::Repo,
        runner: &mut LazyRunner<F>,
    ) -> Result<Listed, CacheError> {
        same_repo(repo, checkout);
        let head = checkout.head(&runner.token()).await?;
        self.tags_at(ansible, repo, head, runner, None).await
    }

    /// [`TagCache::tags_on`] with the HEAD of `repo`'s checkout already
    /// read (sb-repo's `head()`), so `sb list` can read two checkouts'
    /// HEADs at once; a rebuild runs `beside` alongside its listing (the
    /// other repository's, started at once: spec, "Both at once").
    ///
    /// # Errors
    ///
    /// [`CacheError::Step`] when the rebuild's step failed.
    pub(crate) async fn tags_at<F: FnOnce() -> Runner>(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        head: String,
        runner: &mut LazyRunner<F>,
        beside: Option<&mut StartedListing<'_>>,
    ) -> Result<Listed, CacheError> {
        if let Some(tags) = self.fresh(repo, &head) {
            return Ok(Listed { tags, cached: true });
        }
        let tags = self.rebuild_on(ansible, repo, head, runner, beside).await?;
        Ok(Listed {
            tags,
            cached: false,
        })
    }

    /// [`TagCache::refresh`] for a command with no parent step (`sb list
    /// --refresh`; spec, decision 21): `repo`'s tags rebuilt and written
    /// whatever the cache holds, in a top-level step of `runner`, as
    /// [`TagCache::tags_on`]'s rebuild.
    ///
    /// # Errors
    ///
    /// As [`TagCache::tags`].
    pub async fn refresh_on<F: FnOnce() -> Runner>(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        checkout: &sb_repo::Repo,
        runner: &mut LazyRunner<F>,
    ) -> Result<Vec<String>, CacheError> {
        same_repo(repo, checkout);
        let head = checkout.head(&runner.token()).await?;
        self.refresh_at(ansible, repo, head, runner, None).await
    }

    /// [`TagCache::refresh_on`] with the checkout's HEAD already read, as
    /// [`TagCache::tags_at`], `beside` run alongside its listing.
    ///
    /// # Errors
    ///
    /// [`CacheError::Step`] when the rebuild's step failed.
    pub(crate) async fn refresh_at<F: FnOnce() -> Runner>(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        head: String,
        runner: &mut LazyRunner<F>,
        beside: Option<&mut StartedListing<'_>>,
    ) -> Result<Vec<String>, CacheError> {
        self.rebuild_on(ansible, repo, head, runner, beside).await
    }

    /// The listing in a top-level step of `runner`, transient when its
    /// steps are; `beside` (the other repository's listing, started at
    /// once) runs alongside it, and goes on after this step if it hasn't
    /// ended.
    async fn rebuild_on<F: FnOnce() -> Runner>(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        head: String,
        runner: &mut LazyRunner<F>,
        beside: Option<&mut StartedListing<'_>>,
    ) -> Result<Vec<String>, CacheError> {
        let label = label(repo.kind());
        let labels = runner.labels(label.clone(), label);
        runner
            .runner()
            .step(labels, async |step| {
                let token = step.token();
                let listing = self.list_and_record(ansible, repo, head, &token);
                match beside {
                    Some(started) => started.alongside(listing).await,
                    None => listing.await,
                }
            })
            .await
            .map_err(CacheError::Step)
    }

    /// A listing started at once ([`StartedListing`]) waited for in its
    /// own top-level step of `runner`, labelled and transient as a
    /// rebuild's, then recorded as one. A step that doesn't start (after
    /// Ctrl-C) stops the listing and waits for it.
    ///
    /// # Errors
    ///
    /// [`CacheError::Step`] when the step failed (it shows why).
    pub(crate) async fn rebuild_started_on<F: FnOnce() -> Runner>(
        &mut self,
        started: StartedListing<'_>,
        runner: &mut LazyRunner<F>,
    ) -> Result<Vec<String>, CacheError> {
        let label = label(started.repo.kind());
        let labels = runner.labels(label.clone(), label);
        let mut waiting = Some(started);
        let rebuilt = runner
            .runner()
            .step(labels, async |_step| {
                let started = waiting.take().expect("a step's body runs once");
                self.record_started(started).await
            })
            .await;
        if let Some(started) = waiting {
            started.stop().await;
        }
        rebuilt.map_err(CacheError::Step)
    }

    /// A listing started at once, waited for, its entry recorded and the
    /// file written when it changed (a rebuild step's body, as
    /// [`TagCache::refresh`]'s): for a step of the caller's own (`update`,
    /// ops spec, decision 46).
    ///
    /// # Errors
    ///
    /// The listing's error, or the write's.
    pub async fn record_started(
        &mut self,
        started: StartedListing<'_>,
    ) -> anyhow::Result<Vec<String>> {
        let repo = started.repo;
        let (head, listed) = started.finish().await;
        let entry = RepoTags {
            commit: head,
            tags: listed?,
        };
        self.record(repo, &entry)?;
        Ok(entry.tags)
    }

    /// `repo`'s entry dropped and the file written, when it has one;
    /// nothing written otherwise. `update`'s, before it lists a checkout
    /// whose local changes it discarded (ops spec, step 9a): the entry
    /// may hold the tags of local roles under the commit, and a listing
    /// that then fails mustn't leave it valid.
    ///
    /// # Errors
    ///
    /// The write's.
    pub fn forget(&mut self, repo: &Repo) -> anyhow::Result<()> {
        if self.entries.remove(&key(repo)).is_none() {
            return Ok(());
        }
        Ok(self.write()?)
    }

    /// `repo`'s cached tags if valid for its checkout's HEAD, else that
    /// HEAD, for the rebuild.
    async fn lookup(
        &self,
        repo: &Repo,
        checkout: &sb_repo::Repo,
        token: &CancellationToken,
    ) -> Result<Lookup, CacheError> {
        same_repo(repo, checkout);
        let head = checkout.head(token).await?;
        Ok(match self.fresh(repo, &head) {
            Some(tags) => Lookup::Fresh(tags),
            None => Lookup::Stale(head),
        })
    }

    /// `repo`'s tags rebuilt and written, whatever the cache holds
    /// (`update`, `branch` and `branch-sandbox` after a pull; spec,
    /// `refresh(repo, step)`), in a sub-step of `parent`.
    ///
    /// # Errors
    ///
    /// As [`TagCache::tags`].
    pub async fn refresh(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        checkout: &sb_repo::Repo,
        parent: &mut Step,
    ) -> Result<Vec<String>, CacheError> {
        same_repo(repo, checkout);
        let head = checkout.head(&parent.token()).await?;
        self.rebuild(ansible, repo, head, parent).await
    }

    /// The listing in its sub-step of `parent`.
    async fn rebuild(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        head: String,
        parent: &mut Step,
    ) -> Result<Vec<String>, CacheError> {
        let label = label(repo.kind());
        parent
            .step(Labels::new(label.clone(), label), async |step| {
                self.list_and_record(ansible, repo, head, &step.token())
                    .await
            })
            .await
            .map_err(CacheError::Step)
    }

    /// A rebuild step's body: the listing, then the entry recorded and the
    /// file written when it changed.
    async fn list_and_record(
        &mut self,
        ansible: &Ansible,
        repo: &Repo,
        head: String,
        token: &CancellationToken,
    ) -> anyhow::Result<Vec<String>> {
        let tags = ansible.list_tags(repo, token).await?;
        let entry = RepoTags { commit: head, tags };
        self.record(repo, &entry)?;
        Ok(entry.tags)
    }

    /// Store `entry` for `repo` and write the file, unless the entry is
    /// already there as it is (no write: the file and its mtime are
    /// kept). `saltbox_mod` is never stored (spec, "File").
    fn record(&mut self, repo: &Repo, entry: &RepoTags) -> Result<(), RebuildError> {
        if repo.kind() == Kind::Mod {
            return Ok(());
        }
        let value = serde_json::to_value(entry).expect("strings serialize");
        if self.entries.get(&key(repo)) == Some(&value) {
            return Ok(());
        }
        self.entries.insert(key(repo), value);
        self.write()
    }

    /// The whole file, atomically, beneath a handle on its directory
    /// ([`write_beneath`]): the Saltbox root is opened once and the
    /// temporary file and the rename go through that handle, never by
    /// path, so the checkout swapped meanwhile gets nothing. The root's
    /// path is followed as sb-go follows it (a checkout reached through a
    /// link is written in; its owner's playbooks run as root anyway:
    /// ansible spec, Known limits).
    fn write(&self) -> Result<(), RebuildError> {
        let failed = |cause| RebuildError::Write {
            path: self.path.clone(),
            cause,
        };
        let dir = self.path.parent().unwrap_or(Path::new("."));
        let held = rustix::fs::open(dir, ROOT_FLAGS, Mode::empty())
            .map_err(|errno| failed(errno.into()))?;
        let bytes = serde_json::to_vec(&self.entries).expect("JSON values serialize");
        write_beneath(&held, &bytes).map_err(failed)
    }
}

/// `bytes` as [`FILE`] in the directory `dir` holds: a new temporary file
/// beside it (`O_CREAT | O_EXCL | O_NOFOLLOW`, a name of sb's own with
/// the pid and a random part, as sb-config's default copies), mode 0644
/// set explicitly (completion reads it without sudo, under any umask;
/// why not the open's mode alone: the umask narrows it), synced, then
/// renamed over the old one (`renameat`), all through `dir`
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.renameat.html>). Why not
/// tempfile's `NamedTempFile`: it creates and renames by path and has no
/// directory-handle form. The temporary file is removed on every failure.
/// The directory isn't synced after the rename: after a power loss the
/// old file or the new one is there, and either is a valid cache (a
/// corrupt one is rebuilt).
fn write_beneath(dir: &OwnedFd, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = format!(
        ".{FILE}.{}.{:016x}.sb-tmp",
        std::process::id(),
        fastrand::u64(..)
    );
    let fd = rustix::fs::openat(
        dir,
        temporary.as_str(),
        CREATE_FLAGS,
        Mode::from_raw_mode(0o644),
    )?;
    let mut file = std::fs::File::from(fd);
    let written = file
        .write_all(bytes)
        .and_then(|()| file.set_permissions(std::fs::Permissions::from_mode(0o644)))
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            rustix::fs::renameat(dir, temporary.as_str(), dir, FILE).map_err(std::io::Error::from)
        });
    drop(file);
    if written.is_err() {
        let _ = rustix::fs::unlinkat(dir, temporary.as_str(), AtFlags::empty());
    }
    written
}

/// A tag listing started at once with another repository's (ansible
/// spec, "Both at once"; ops spec, decision 46): Sandbox's beside
/// Saltbox's. Its child starts when it is first polled: by
/// [`StartedListing::alongside`], the other listing's step body, then by
/// the step that waits for it ([`TagCache::record_started`]). Why not a
/// spawned task: `tokio::spawn` needs `'static`, and the listing borrows
/// the [`Ansible`] and the [`Repo`]; sb's runtime is current-thread, so
/// a task would run no more at once than a future (the work is in the
/// child processes); and a dropped future drops exec's run, which kills
/// the child at once (tokio's `kill_on_drop`), where an aborted task is
/// dropped only when the runtime polls it again, and sb may exit first.
/// Every early return still calls [`StartedListing::stop`], which ends
/// the child's group as a Ctrl-C does and waits for it.
pub struct StartedListing<'a> {
    repo: &'a Repo,
    head: String,
    token: CancellationToken,
    listing: Pin<Box<dyn Future<Output = anyhow::Result<Vec<String>>> + Send + 'a>>,
    /// Whether the listing has been polled (its child started).
    polled: bool,
    /// Its result, once it ended alongside another step.
    done: Option<anyhow::Result<Vec<String>>>,
}

impl<'a> StartedListing<'a> {
    /// `repo`'s listing (ansible's one listing, [`Ansible::list_tags`]),
    /// to be recorded for `head`; it stops with `token` (a child token of
    /// it), or with [`StartedListing::stop`].
    #[must_use]
    pub fn start(
        ansible: &'a Ansible,
        repo: &'a Repo,
        head: String,
        token: &CancellationToken,
    ) -> Self {
        let token = token.child_token();
        let listing_token = token.clone();
        Self {
            repo,
            head,
            token,
            listing: Box::pin(async move { ansible.list_tags(repo, &listing_token).await }),
            polled: false,
            done: None,
        }
    }

    /// `main` run to its end, this listing polled alongside it (started,
    /// its output read), its result kept if it ends first. tokio's
    /// `select!` in a loop over a pinned future, as its tutorial's
    /// "Resuming an async operation"
    /// (<https://tokio.rs/tokio/tutorial/select#resuming-an-async-operation>),
    /// the ended branch disabled by its precondition, as "Modifying a
    /// branch" (<https://tokio.rs/tokio/tutorial/select#modifying-a-branch>).
    /// `biased`, the listing first, so it has been polled (its child
    /// started) whenever `polled` says so, even when `main` ends at its
    /// first poll.
    pub async fn alongside<T>(&mut self, main: impl Future<Output = T>) -> T {
        let mut main = std::pin::pin!(main);
        self.polled = true;
        loop {
            tokio::select! {
                biased;
                listed = &mut self.listing, if self.done.is_none() => self.done = Some(listed),
                out = &mut main => return out,
            }
        }
    }

    /// Its HEAD and its result, waited for.
    async fn finish(mut self) -> (String, anyhow::Result<Vec<String>>) {
        let listed = match self.done.take() {
            Some(listed) => listed,
            None => self.listing.as_mut().await,
        };
        (std::mem::take(&mut self.head), listed)
    }

    /// Its child stopped (the token cancelled: exec's group stop, SIGTERM,
    /// the grace, SIGKILL) and waited for, for a command that returns
    /// before the step that would wait for it. A listing never polled has
    /// no child: it is dropped.
    pub async fn stop(mut self) {
        self.token.cancel();
        if self.polled && self.done.is_none() {
            // Its result is of no use now: stopped, or ended meanwhile.
            let _stopped = self.listing.as_mut().await;
        }
    }
}

impl fmt::Debug for StartedListing<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartedListing")
            .field("repo", &self.repo)
            .field("head", &self.head)
            .field("polled", &self.polled)
            .field("done", &self.done.is_some())
            .finish_non_exhaustive()
    }
}

/// What the cache holds for a repository at its HEAD.
enum Lookup {
    /// Valid tags.
    Fresh(Vec<String>),
    /// Nothing valid: the HEAD commit a rebuild records.
    Stale(String),
}

/// A term-ui runner started by its first step, for a command whose
/// rebuilds have no parent step (`install`, `list`; the M32 follow-up,
/// settled in M33): sb-go prints nothing when the cache is valid, and a
/// started runner shows its title from its first step on (term-ui holds
/// it back only for transient steps). `start` is the command's own
/// [`Runner::start`] (its title, shutdown and run log), as sb-release's
/// `self_update` takes one. Why not a runner started up front: its title
/// would print on every run. The start is std's `LazyCell`
/// (<https://doc.rust-lang.org/std/cell/struct.LazyCell.html#method.force_mut>).
/// Dropping it ends the runner's drawing, if it started ([`Runner`]'s
/// `Drop` does what its `finish` does): before an attached run (exec
/// refuses one while a runner is live) or a command's output.
pub struct LazyRunner<F> {
    runner: LazyCell<Runner, F>,
    token: CancellationToken,
    transient: bool,
}

impl<F: FnOnce() -> Runner> LazyRunner<F> {
    /// Not started yet; `token` is the run's (the shutdown's), for what
    /// runs before the first step (the HEAD read).
    pub fn new(token: CancellationToken, start: F) -> Self {
        Self {
            runner: LazyCell::new(start),
            token,
            transient: false,
        }
    }

    /// Every step started on it is transient (term-ui's
    /// `Labels::transient`): [`TagCache::tags_on`]'s and
    /// [`TagCache::refresh_on`]'s rebuilds and `sb
    /// list -m`'s listing show while they run; when every step
    /// succeeded they are gone, title included, and when one failed the
    /// whole tree stays. `sb list`'s runner
    /// is, its output being the tags (spec, decision 18); `install`'s
    /// isn't, so its rebuild steps stay.
    #[must_use]
    pub fn transient(self) -> Self {
        Self {
            transient: true,
            ..self
        }
    }

    /// A step's labels, transient when this runner's are.
    pub(crate) fn labels(&self, running: impl Into<String>, done: impl Into<String>) -> Labels {
        let labels = Labels::new(running, done);
        if self.transient {
            labels.transient()
        } else {
            labels
        }
    }

    /// The run's token, for what runs before the first step (the HEAD
    /// read in [`TagCache::tags_on`]).
    #[must_use]
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// Whether a step has started it.
    #[must_use]
    pub fn started(&self) -> bool {
        LazyCell::get(&self.runner).is_some()
    }

    /// The runner, started now if it wasn't.
    pub(crate) fn runner(&mut self) -> &mut Runner {
        LazyCell::force_mut(&mut self.runner)
    }
}

impl<F: FnOnce() -> Runner> fmt::Debug for LazyRunner<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LazyRunner")
            .field("started", &self.started())
            .finish_non_exhaustive()
    }
}

/// The step's label for `kind`'s rebuild, sb-go's in every command
/// (cmd/update.go:300, cmd/branch.go:95): running, done and failed alike,
/// as sb-go's `normalizeTaskSpec` has a task with only its running text.
#[must_use]
pub fn label(kind: Kind) -> String {
    let name = match kind {
        Kind::Saltbox => "Saltbox",
        Kind::Sandbox => "Sandbox",
        Kind::Mod => "Saltbox_mod",
    };
    format!("Updating {name} tags cache")
}

/// A caller's two handles name one directory and a cacheable repository:
/// a mismatch would store one repository's commit under the other's key;
/// `saltbox_mod` would be listed on every call and never stored (a bug in
/// the caller, M-PANIC-ON-BUG, checked in debug builds).
fn same_repo(repo: &Repo, checkout: &sb_repo::Repo) {
    debug_assert_eq!(checkout.path(), repo.dir(), "one repository's handles");
    debug_assert_ne!(repo.kind(), Kind::Mod, "saltbox_mod is never cached");
}

/// `repo`'s key: its absolute path, as sb-go's layout writes it.
fn key(repo: &Repo) -> String {
    repo.dir().to_string_lossy().into_owned()
}

/// The tags of `--list-tags` output (sb-go `PrepareAnsibleListTags`): the
/// first `TASK TAGS: [...]` after escape sequences are dropped (term-ui's
/// `DisplayText`; defensive: ansible-core 2.21.3 prints it plain even
/// under Saltbox's `force_color`, spec "Verification notes"), split on
/// `,` and each trimmed; `[]` is none.
fn parse_list_tags(stdout: &str, playbook: &str) -> Result<Vec<String>, RebuildError> {
    let plain = DisplayText::from_bytes(stdout.as_bytes(), false);
    let inner = TASK_TAGS
        .captures(plain.as_str())
        .and_then(|caps| caps.get(1))
        .ok_or_else(|| RebuildError::NoTaskTags(playbook.to_string()))?
        .as_str()
        .trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    Ok(inner.split(',').map(|tag| tag.trim().to_string()).collect())
}

impl Ansible {
    /// `ansible-playbook <playbook> --become --list-tags --skip-tags=always`
    /// in `repo`'s directory, captured (spec, "Rebuild"; one listing for
    /// every writer, decision 10), its tags.
    ///
    /// # Errors
    ///
    /// The child couldn't start, didn't exit 0 (exec's `Failed`, with
    /// stderr's last lines), or printed no `TASK TAGS:` line.
    pub async fn list_tags(
        &self,
        repo: &Repo,
        token: &CancellationToken,
    ) -> anyhow::Result<Vec<String>> {
        let captured = Cmd::new(self.program())
            .cwd(repo.dir())
            .arg(repo.kind().playbook())
            .arg("--become")
            .arg("--list-tags")
            .arg("--skip-tags=always")
            .capture(token)
            .await?
            .check()?;
        Ok(parse_list_tags(&captured.stdout, repo.kind().playbook())?)
    }
}

#[cfg(test)]
mod tests;
