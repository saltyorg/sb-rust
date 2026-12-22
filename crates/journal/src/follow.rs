//! Following a journal (`Journal::follow`, `Follower::drain`): its files
//! kept open, a position per file, and an inotify watch on the directories
//! they are in, ported from proto-journal's `Follow` (query.rs) and its
//! follow loop (main.rs `watch`, `watch_dirs`, `classify` and the
//! rescans).
//!
//! sd-journal keeps a position per file the same way (`next_beyond_location`,
//! v249 to v259 sd-journal.c); what differs is that a file is held by its
//! inode, not its name, so a rotation's rename doesn't reopen it and a
//! vacuumed file is still read to its end.
//!
//! Every drain reads every open file that isn't sealed and read to its
//! end, not only the one an event named: journald raises each file's
//! `IN_MODIFY` from its own coalesced timer (journal-file.c
//! `schedule_post_change`, 250 ms in journald), so two files written at
//! once notify in either order. A header read per file is the whole cost
//! when nothing was written, plus, on 24.04 and 26.04, a read of the tail
//! entry of each file whose header changed, for the boot table.
//!
//! Its files are read again after a cut the way a page reads them: each
//! drain reads every header first (`JournalFile::refresh`), which caps the
//! reads at the file's length then, so a guessed read near a cut fails
//! with the system's error (`Io`) only when the cut falls inside that
//! drain. Such a failure is waited for once, like any other read
//! (`Wait::Entry`), and the next drain reads the header again first.

use crate::boots::BootOrder;
use crate::file::{ArrayCursor, Entry, JournalFile, Tail};
use crate::open::Opener;
use crate::rules::Group;
use crate::walk::{self, Candidate, Payloads};
use crate::{
    Batch, BootRule, Copied, Cursor, Journal, Limits, OpenError, PageEnd, Query, ReadError,
    ReadErrorKind, ReadErrors, Record, Roots,
};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, OsStr};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The newest entry shown, and the directory of the file it came from:
/// what a followed entry is checked against (`seen`).
#[derive(Debug, Clone)]
struct Last {
    location: Cursor,
    dir: Option<PathBuf>,
    /// The entries at `location`'s stamp taken as shown, `location` among
    /// them: those the follow showed, and at its start every entry of the
    /// page's newest's directory at that stamp (`Burst::page_end`).
    burst: Burst,
}

/// The identities of the entries shown at one stamp (boot, monotonic and
/// realtime times): one burst at most, started again when the stamp moves
/// on (`took`). journald stamps every entry of one event-loop pass alike
/// (`sd_event_now`), so a flush's copies of a burst differ from each
/// other only by their XOR hashes, and each is checked against them all,
/// not only against the newest (follow-M1). The stamp once and the
/// hashes, at most `BURST_MAX`.
#[derive(Debug, Clone, Default)]
struct Burst {
    stamp: Option<Cursor>,
    xors: HashSet<u64>,
}

/// The most XOR hashes a follow keeps of one burst, about 512 KiB, and the
/// most entries `Burst::page_end` walks back. journald's stream reads give
/// a few thousand entries at one stamp; past this, a flush's copies of the
/// rest are shown again, which only a crafted file can cause.
const BURST_MAX: usize = 65_536;

/// Whether two entries have one journald stamp: the same boot and the
/// same monotonic and realtime times.
fn same_stamp(a: &Cursor, b: &Cursor) -> bool {
    a.boot_id == b.boot_id && a.monotonic == b.monotonic && a.realtime == b.realtime
}

impl Burst {
    /// One entry's burst.
    fn of(c: Cursor) -> Self {
        let mut b = Self::default();
        b.took(c);
        b
    }

    /// Add `file`'s entries at the burst's stamp: walked back from its
    /// newest, past entries newer than the stamp (written since the page),
    /// to the first one older or of another boot. Unfiltered, as a follow
    /// drops a copy before matching it. An entry that can't be read is
    /// passed over (the follow's read reports it); at most `BURST_MAX`
    /// entries are read.
    fn page_end(&mut self, file: &JournalFile) {
        let Some(stamp) = self.stamp else { return };
        for r in file.all_entries_rev().take(BURST_MAX) {
            let Ok(e) = r.and_then(|off| file.entry(off)) else {
                continue;
            };
            let l = walk::location(file, &e);
            if self.at_stamp(&l) {
                self.add(l.xor_hash);
            } else if l.boot_id != stamp.boot_id || l.monotonic <= stamp.monotonic {
                return;
            }
        }
    }

    /// `c` was just shown: one more of the burst at its stamp, or the
    /// first of a new one.
    fn took(&mut self, c: Cursor) {
        if !self.at_stamp(&c) {
            self.stamp = Some(c);
            self.xors.clear();
        }
        self.add(c.xor_hash);
    }

    fn add(&mut self, xor: u64) {
        if self.xors.len() < BURST_MAX {
            self.xors.insert(xor);
        }
    }

    /// Whether `l` has the burst's stamp.
    fn at_stamp(&self, l: &Cursor) -> bool {
        self.stamp.as_ref().is_some_and(|s| same_stamp(s, l))
    }

    /// Whether `l` has the identity of one of the burst's entries (boot,
    /// monotonic and realtime stamps, XOR hash), as a flush copies it.
    fn has(&self, l: &Cursor) -> bool {
        self.at_stamp(l) && self.xors.contains(&l.xor_hash)
    }
}

impl Last {
    /// Whether `file` is in the directory this entry came from: if so, an
    /// entry there is new by sd-journal's order; if not, by `is_old`
    /// (`seen`).
    fn in_dir_of(&self, file: &JournalFile) -> bool {
        self.dir
            .as_deref()
            .is_some_and(|d| file.path.parent() == Some(d))
    }
}

/// What a followed file waits one drain for before it reports and skips
/// it (or, for the header and the entry list, reports it and stops): each
/// kind its own, so one kind's wait isn't spent by another's at the same
/// position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// The header couldn't be read.
    Header,
    /// The entry list couldn't be read.
    List,
    /// An item that can't be an entry offset: a slot not written yet, or
    /// a bogus value.
    Slot,
    /// The entry, or one of its DATA objects, couldn't be read.
    Entry,
}

/// A followed file's tail for the boot table (`JournalFile::tail`), read
/// again only when its header names another (sd-journal reads a file's
/// tail again before each step when the file changed: v255
/// `next_beyond_location` on a changed mtime, v259 on a new tail offset).
#[derive(Debug, Default)]
struct TailCache {
    /// The header's entry count and tail offsets the tail was read for.
    key: Option<(u64, Option<u64>, u64)>,
    tail: Option<Tail>,
    /// The main list's newest readable entry, when `tail` needed it (a
    /// header whose tail can't be read).
    newest: Option<(u64, Entry)>,
    /// 259.9's machine id from the tail entry.
    machine: Machine,
}

/// A tail entry's machine id (`JournalFile::tail_machine_id`), read only
/// when the boot table asks for it.
#[derive(Debug, Default, Clone, Copy)]
enum Machine {
    #[default]
    Unread,
    Read(Option<[u8; 16]>),
}

impl TailCache {
    /// Read `file`'s tail again if its header names another one.
    fn update(&mut self, file: &JournalFile) {
        let h = &file.header;
        let key = (h.n_entries, h.tail_entry_offset, h.tail_object_offset);
        if self.key == Some(key) {
            return;
        }
        *self = Self {
            key: Some(key),
            tail: file.tail(None),
            ..Self::default()
        };
        // `tail` falls back to the main list's newest entry only when the
        // tail the header names can't be read: walk the list only then.
        if self.tail.is_none() && h.tail_entry_offset.unwrap_or(h.tail_object_offset) != 0 {
            self.newest = file.all_entries_rev().find_map(|r| {
                let off = r.ok()?;
                Some((off, file.entry(off).ok()?))
            });
            self.tail = file.tail(self.newest.as_ref());
        }
    }

    /// The tail entry's machine id (`JournalFile::tail_machine_id`), read
    /// once per tail.
    fn machine(&mut self, file: &JournalFile) -> Option<[u8; 16]> {
        if let Machine::Read(id) = self.machine {
            return id;
        }
        let id = file.tail_machine_id(self.newest.as_ref());
        self.machine = Machine::Read(id);
        id
    }
}

#[derive(Debug)]
struct Followed {
    file: JournalFile,
    /// Entries of the file's entry list read so far.
    pos: u64,
    cursor: Option<ArrayCursor>,
    /// Where entries already shown may be (`Copies`).
    copies: Copies,
    /// Per group, per term, per value: its DATA object here, once it
    /// exists (a value seen for the first time gets one later).
    resolved: Vec<Vec<Vec<Option<u64>>>>,
    /// A lookup here failed and that was reported: one report per file.
    lookup_reported: bool,
    /// Rescans in a row that didn't list this file: 0 while it is still
    /// listed in the journal directories.
    unlisted: u8,
    /// Per kind (`Wait as usize`), the position whose read failed on an
    /// earlier drain: it is retried once, as the file may have been caught
    /// mid-write ("Concurrency"), then reported. One slot per kind, so
    /// failures of two kinds alternating at one position can't keep
    /// erasing each other's mark and wait forever.
    failed: [Option<u64>; 4],
    /// The file couldn't be read twice in a row and that was reported;
    /// cleared by the next good read.
    stuck: bool,
    /// Archived or renamed to `.journal~`, seen by a header read: no
    /// further writes come.
    sealed: bool,
    /// Its tail, for the boot table.
    tail: TailCache,
    /// Whether the page read it (`Origin`).
    origin: Origin,
}

/// Whether the page read a followed file: its inode and file id were in
/// the page's end (`Follow::start`), or the follow found it new (at its
/// start, or by a rescan), where a flush can have copied entries the page
/// showed (`take_copy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Page,
    New,
}

/// Which of a followed file's entries may be ones already shown, so they
/// are checked against the last entry shown (`seen`): copies a flush
/// wrote to a file found while following. Past them the position alone
/// decides, so an entry a slower file delivers late is still shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copies {
    /// Those numbered below this.
    Until(u64),
    /// A file opened while following: its leading entries, up to the
    /// first one that is new (a flush writes all its copies before any new
    /// entry).
    Leading,
}

/// The follow's files and positions, read by `poll`; `Follower` adds the
/// watches.
#[derive(Debug)]
struct Follow {
    files: Vec<Followed>,
    last: Option<Last>,
    /// Errors opening files (at the start and by rescans) and watching,
    /// shown with the next poll's.
    pending: Vec<ReadError>,
    /// Listed files that failed to open at the last rescan, each with the
    /// inode its name had: a newer file under the same name (the next
    /// system.journal of a rotation) is a first failure of its own.
    unopened: Vec<(PathBuf, (u64, u64))>,
    /// Opens the files a rescan finds, counting as the journal's opener.
    opener: Opener,
    /// The release's order between boots.
    rule: BootRule,
    /// What the page showed past its end's newest entry (`PageEnd`): one
    /// copy of each is dropped from a file the page didn't read. At most
    /// the page's records, and only used up, never cleared: a copy can come
    /// at a later poll (a flush after the follow started).
    shown: Vec<Copied>,
    /// The most payload bytes a poll's cache held after reading a file.
    #[cfg(test)]
    held_peak: usize,
}

impl Follow {
    /// Continue from `from`, a page's end (journal spec, "Starting a
    /// follow"), with its newest entry as the last one shown. A file the
    /// page read (its inode and file id) goes on from the entry count it
    /// recorded; one it didn't from after its newest entry at or below
    /// that newest entry (`first_new`). Every entry from there on was
    /// written after the page, and none is checked against the page's
    /// newest entry, so an entry a slower file delivers late is still
    /// shown; a copy among them of an entry another file gives in the same
    /// poll is the merge's to drop. Flush copies appended to a /var file
    /// the page read, of /run entries the page saw (a page and follow on
    /// either side of a flush), are shown again, as Difference 13 says of
    /// a followed file. From a file the page didn't read (a /var file a
    /// flush created, or one a later rescan finds), one copy of each entry
    /// the page showed past its newest is dropped (`take_copy`), so those
    /// aren't shown twice. `pending` are the errors opening the files gave.
    fn start(
        files: Vec<JournalFile>,
        from: &PageEnd,
        opener: Opener,
        rule: BootRule,
        pending: Vec<ReadError>,
    ) -> Self {
        let mut follow = Self {
            files: files.into_iter().map(|f| Followed::new(f, 0)).collect(),
            last: from.newest.as_ref().map(|(location, dir)| Last {
                location: *location,
                dir: dir.clone(),
                burst: Burst::of(*location),
            }),
            pending,
            shown: from.shown.clone(),
            unopened: Vec::new(),
            opener,
            rule,
            #[cfg(test)]
            held_peak: 0,
        };
        // The burst the page ended at: the entries at its newest's stamp
        // in that entry's directory (follow-M1), read once here rather
        // than by every page.
        if let Some(l) = follow.last.as_mut() {
            for f in &follow.files {
                if l.in_dir_of(&f.file) {
                    l.burst.page_end(&f.file);
                }
            }
        }
        let boots = follow.boots();
        let last = follow.last.as_ref();
        for f in &mut follow.files {
            let h = &f.file.header;
            // The same file, not a new one journald made at the inode once
            // the page's was freed (ext4 reuses inodes): its file id, and no
            // fewer entries than the page counted.
            let read = from.files.iter().find(|e| {
                e.inode == f.file.inode && e.file_id == h.file_id && e.n_entries <= h.n_entries
            });
            if read.is_some() {
                f.origin = Origin::Page;
            }
            f.pos = match read {
                Some(e) => e.n_entries,
                None => first_new(&f.file, last, &boots),
            };
        }
        follow
    }

    /// Rescan, listing the directories again while a rotation changes them.
    ///
    /// As a page opens its files (`walk::open_listed`, Difference 11): a
    /// rotation between the listing and the opens renames the active file
    /// away and its successor takes the name, so the successor would open
    /// without it and be shown first. The renamed file, opened at a later
    /// rescan, would then hold only entries older than the last shown, all
    /// taken for copies (`Copies::Leading`). So `list`'s listing is matched
    /// (`rescan`), listed again, and matched again while it changes, up to
    /// `walk::RELISTS` times: both files open in this rescan, and the
    /// poll's merge orders them. Each match starts from the state before
    /// the rescan (its errors, failed opens and `unlisted` counts), so the
    /// last match's listing decides, as one rescan would.
    fn rescan_listed(&mut self, mut list: impl FnMut() -> walk::Listing) {
        let pending = self.pending.len();
        let unopened = self.unopened.clone();
        let unlisted: HashMap<(u64, u64), u8> = self
            .files
            .iter()
            .map(|f| (f.file.inode, f.unlisted))
            .collect();
        let mut listing = list();
        for _ in 0..walk::RELISTS {
            self.rescan(&listing.paths);
            let again = list();
            if again.paths == listing.paths {
                self.pending.extend(again.errors);
                return;
            }
            listing = again;
            self.pending.truncate(pending);
            self.unopened.clone_from(&unopened);
            for f in &mut self.files {
                f.unlisted = unlisted.get(&f.file.inode).copied().unwrap_or(0);
            }
        }
        self.rescan(&listing.paths);
        self.pending.extend(listing.errors);
        self.pending
            .push(ReadError::of_page(ReadErrorKind::ListChanging));
    }

    /// Match the open files to `paths` (the journal directories' listing,
    /// in search order): a known inode keeps its position under its new
    /// name, a new file is read from its start, and one no longer listed
    /// is read to its end, then closed once deleted. The errors one call
    /// adds are one per listed file at most, so they are bounded by the
    /// file count (a file that keeps failing to open is reported again
    /// at each later rescan).
    fn rescan(&mut self, paths: &[PathBuf]) {
        let mut old = std::mem::take(&mut self.files);
        let unopened = std::mem::take(&mut self.unopened);
        // Each name's own inode, not a symlink's target: a symlinked
        // journal file is opened, and refused, as a page opens it
        // (Difference 4). Read once, so the inodes listed and the ones
        // matched below are the same (a rename over a name between two
        // reads would list one and match another).
        let found: Vec<(&PathBuf, (u64, u64))> = paths
            .iter()
            .filter_map(|p| {
                let meta = std::fs::symlink_metadata(p).ok()?;
                Some((p, (meta.dev(), meta.ino())))
            })
            .collect();
        // The inodes listed now: an open file still among them is no
        // file's copy, whatever ids two files share.
        let listed: HashSet<(u64, u64)> = found.iter().map(|&(_, inode)| inode).collect();
        for (p, inode) in found {
            if let Some(i) = old.iter().position(|f| f.file.inode == inode) {
                let mut f = old.swap_remove(i);
                f.file.path.clone_from(p);
                f.unlisted = 0;
                self.files.push(f);
                continue;
            }
            match JournalFile::open_with(p, &self.opener) {
                // The same file under a new inode: where journald can't
                // clear FS_NOCOW_FL on an archived file (btrfs; overlayfs
                // in follow.sh's containers) it rewrites it as a copy
                // renamed over the name (journal-file-util.c,
                // copy_file_atomic_at_full). The file id is in the copied
                // header, and the offsets are the same, so its position
                // carries over instead of the whole file being read again.
                // Only from a file whose inode is no longer listed, as the
                // copy replaced it: when both inodes are listed they are
                // two files (a journal file copied with `cp`, or crafted
                // files whose ids are zero), as sd-journal tells files
                // apart by path and inode (`add_any_file`, systemd v255
                // sd-journal.c).
                Ok(file) => {
                    let same = old.iter().position(|f| {
                        f.file.header.file_id == file.header.file_id
                            && !listed.contains(&f.file.inode)
                    });
                    if let Some(i) = same {
                        let mut f = old.swap_remove(i);
                        f.file = file;
                        f.unlisted = 0;
                        self.files.push(f);
                    } else {
                        let mut f = Followed::new(file, 0);
                        f.copies = Copies::Leading;
                        self.files.push(f);
                    }
                }
                // A file journald is creating may not have its header yet:
                // it stays unopened, its next modification rescans, and
                // only a second failure is reported.
                Err(e) => {
                    let failed = (p.clone(), inode);
                    if unopened.contains(&failed) {
                        self.pending.push(e);
                    }
                    self.unopened.push(failed);
                }
            }
        }
        for mut f in old {
            f.unlisted = f.unlisted.saturating_add(1);
            self.files.push(f);
        }
    }

    /// Whether `path` is one of the open files.
    fn has(&self, path: &Path) -> bool {
        self.files.iter().any(|f| f.file.path == path)
    }

    /// Whether `path` failed to open at the last rescan.
    fn is_unopened(&self, path: &Path) -> bool {
        self.unopened.iter().any(|(p, _)| p == path)
    }

    /// The order between boots for this poll: on 24.04 and 26.04 the
    /// table of the files' tails as their headers give them now, so it is
    /// kept current as files grow and appear (decision 11).
    fn boots(&mut self) -> BootOrder {
        let table = |files: &mut [Followed]| {
            for f in files.iter_mut() {
                f.tail.update(&f.file);
            }
            BootOrder::of(files.iter().map(|f| f.tail.tail))
        };
        match self.rule {
            BootRule::Realtime => BootOrder::none(),
            BootRule::NewestTail => table(&mut self.files),
            BootRule::NewestTailEntryMachine => {
                let files = &mut self.files;
                let mut boots = table(files);
                boots.name_machines(|i| {
                    let f = &mut files[i];
                    f.tail.machine(&f.file)
                });
                boots
            }
        }
    }

    /// The matching entries appended since the last poll, oldest first,
    /// and what went wrong. Entries already shown, and copies of them from
    /// a flush, are dropped (`Copies`, `seen`).
    ///
    /// Each file's new matches are decoded as they are read, with each
    /// DATA object read once per poll (`walk::record`'s cache, as a page
    /// uses), so a DATA object that fails to read is retried with its
    /// entry; copies of shown entries are dropped before decoding. The
    /// files' candidates are then merged (`merge`), ordered as the
    /// release's journalctl orders them (`boots`).
    ///
    /// Each file reads within the output limit (`limit`) per poll, as a
    /// page does: a file stops at the entry that doesn't fit, without
    /// moving past it, so the next poll goes on from there and nothing is
    /// lost (`Batch::more`). An entry larger than the whole limit is
    /// skipped, reported, and what it read leaves the cache with it. The
    /// errors one poll reports are capped as a page's are.
    fn poll(&mut self, groups: &[Group], limit: usize) -> Batch {
        let mut errors = ReadErrors::default();
        for e in self.pending.drain(..) {
            errors.add_open(e);
        }
        // The reads marked to wait (`waited`) before this poll: one marked
        // since is read again at the next poll.
        let marked: Vec<[Option<u64>; 4]> = self.files.iter().map(|f| f.failed).collect();
        // Every header first, so the boot table is the files' as of now;
        // and every entry read within the limit, as a page bounds them.
        let fresh: Vec<bool> = self
            .files
            .iter_mut()
            .map(|f| {
                f.file.bound_entries(limit);
                f.refresh(&mut errors)
            })
            .collect();
        let boots = self.boots();
        let mut streams: Vec<Vec<Candidate>> = Vec::new();
        let mut decoded: HashMap<(usize, u64), Record> = HashMap::new();
        let mut payloads = Payloads::default();
        let mut reached = false;
        let shown = &mut self.shown;
        for (i, f) in self.files.iter_mut().enumerate() {
            // Each file its own limit: one file's burst can't defer
            // another's entries past a `last` they are older than (where
            // `Copies` would take them for copies), and an entry
            // larger than the limit is first in its file's next poll, so
            // it is skipped rather than deferred again behind a busy file.
            // The poll holds at most the open files' limits together; only
            // the files still written have new entries.
            let mut budget = Budget {
                limit,
                left: limit,
                reached: false,
            };
            let mut candidates = Vec::new();
            if fresh[i] {
                let read = Read {
                    file: i,
                    groups,
                    last: self.last.as_ref(),
                    boots: &boots,
                };
                let stream = f.read_new(&read, &mut payloads, &mut budget, &mut errors);
                #[cfg(test)]
                {
                    self.held_peak = self.held_peak.max(payloads.held());
                }
                for (c, r) in stream {
                    // A copy of an entry the page showed, in a file the page
                    // didn't read (a flush between the page and the follow).
                    let dir = f.file.path.parent();
                    if f.origin == Origin::New && take_copy(shown, &c.location, dir) {
                        continue;
                    }
                    decoded.insert((c.file, c.offset), r);
                    candidates.push(c);
                }
            }
            reached |= budget.reached;
            streams.push(candidates);
        }
        let dirs: Vec<Option<&Path>> = self.files.iter().map(|f| f.file.path.parent()).collect();
        // Taken for the merge, and given back with what it took.
        let burst = self
            .last
            .as_mut()
            .map_or_default(|l| std::mem::take(&mut l.burst));
        let (picked, burst) = merge(&streams, |a, b| dirs[a] == dirs[b], &boots, burst);
        let out: Vec<Record> = picked
            .iter()
            .filter_map(|c| decoded.remove(&(c.file, c.offset)))
            .collect();
        if let Some(c) = picked.last() {
            self.last = Some(Last {
                location: c.location,
                dir: dirs[c.file].map(Path::to_path_buf),
                burst,
            });
        } else if let Some(l) = self.last.as_mut() {
            l.burst = burst;
        }
        // A read waits for the next poll: worth making without a wake. (A
        // listed file that didn't open is opened again by a rescan only,
        // at an event, never by a poll.)
        let waiting = self
            .files
            .iter()
            .zip(&marked)
            .any(|(f, before)| f.failed != *before && f.failed.iter().any(Option::is_some));
        self.files.retain(Followed::keep);
        Batch {
            records: out,
            more: reached,
            waiting,
            errors,
        }
    }
}

/// One poll's output limit for one file: what is left, and whether the
/// file stopped at it.
#[derive(Debug)]
struct Budget {
    limit: usize,
    left: usize,
    reached: bool,
}

/// What a file's read in one poll is checked against.
struct Read<'a> {
    /// The file's index, for its candidates.
    file: usize,
    groups: &'a [Group],
    last: Option<&'a Last>,
    boots: &'a BootOrder,
}

impl Followed {
    /// The query's values are looked up at the first read with entries
    /// (`read_new`), where a failed lookup can be reported.
    fn new(file: JournalFile, pos: u64) -> Self {
        Self {
            file,
            pos,
            cursor: None,
            copies: Copies::Until(0),
            resolved: Vec::new(),
            lookup_reported: false,
            unlisted: 0,
            failed: [None; 4],
            stuck: false,
            sealed: false,
            tail: TailCache::default(),
            origin: Origin::New,
        }
    }

    /// Whether to keep the file open after a poll. One no longer listed
    /// is kept while it still has a name (renamed between a listing and
    /// the stat of its old name, as a rotation can be; the next rescan
    /// finds it), at most two rescans, and once deleted until read to its
    /// end or reported unreadable.
    fn keep(&self) -> bool {
        if self.listed() {
            return true;
        }
        let linked = self.file.metadata().is_ok_and(|m| m.nlink() > 0);
        if linked && self.unlisted < 2 {
            return true;
        }
        !self.stuck && self.pos < self.file.header.n_entries
    }

    /// Still listed in the journal directories at the last rescan.
    fn listed(&self) -> bool {
        self.unlisted == 0
    }

    /// Read the header again, unless the file is sealed and read to its
    /// end; whether to read its entries now. A header that can't be read
    /// is waited for once, then reported.
    fn refresh(&mut self, errors: &mut ReadErrors) -> bool {
        // A file sealed (archived, or renamed to `.journal~` by a journald
        // that found it dirty) and read to its end is never written again.
        // Sealed is only set from a header read after the seal, so its
        // count is final.
        if self.sealed && self.pos >= self.file.header.n_entries {
            return false;
        }
        if let Err(e) = self.file.refresh() {
            self.stuck = self.failure(Wait::Header, e, errors);
            return false;
        }
        self.sealed = self.file.header.archived()
            || self.file.path.extension().is_some_and(|x| x == "journal~");
        true
    }

    /// Look up the values not found here yet: a few reads of the hash
    /// table each. A failed lookup leaves its value unresolved, looked up
    /// again on the next poll (an entry carrying it doesn't match until
    /// then: Difference 16); the first failure in this file is reported,
    /// once.
    fn resolve(&mut self, groups: &[Group], errors: &mut ReadErrors) {
        if self.resolved.is_empty() {
            self.resolved = groups
                .iter()
                .map(|g| g.iter().map(|t| vec![None; t.len()]).collect())
                .collect();
        }
        for (g, group) in groups.iter().enumerate() {
            for (t, term) in group.iter().enumerate() {
                for (v, payload) in term.iter().enumerate() {
                    if self.resolved[g][t][v].is_some() {
                        continue;
                    }
                    match self.file.find_data(payload) {
                        Ok(Some(d)) => self.resolved[g][t][v] = Some(d.offset),
                        Ok(None) => {}
                        Err(e) => {
                            if !self.lookup_reported {
                                self.lookup_reported = true;
                                errors.add(ReadError {
                                    kind: crate::file::in_context(
                                        "a lookup failed; entries with that value are left out until it reads",
                                        e.kind,
                                    ),
                                    path: e.path,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// An empty query matches all; otherwise some group whose every term
    /// has a value among the entry's items. Matching by the items, not by
    /// the values' entry lists as a page walks them, is why the follow
    /// shows an entry journald was cut off from linking (Difference 12).
    fn matches(&self, groups: &[Group], e: &Entry) -> bool {
        groups.is_empty()
            || self.resolved.iter().any(|group| {
                group.iter().all(|term| {
                    term.iter()
                        .any(|v| v.is_some_and(|off| e.items.contains(&off)))
                })
            })
    }

    /// Whether `kind` already had its wait at this position: if not, it
    /// is marked and the caller waits for the next poll.
    fn waited(&mut self, kind: Wait) -> bool {
        if self.failed[kind as usize] == Some(self.pos) {
            return true;
        }
        self.failed[kind as usize] = Some(self.pos);
        false
    }

    /// A read of the file failed at `pos`: the first time it is retried on
    /// the next poll; the second time it is reported (unless the file is
    /// deleted and was already read to its end: vacuum deallocates a file
    /// before it unlinks it, so it can read as zeros) and true is returned.
    fn failure(&mut self, kind: Wait, e: ReadError, errors: &mut ReadErrors) -> bool {
        if !self.waited(kind) {
            return false;
        }
        let drained = !self.listed() && self.pos >= self.file.header.n_entries;
        if !self.stuck && !drained {
            errors.add(e);
        }
        true
    }

    /// The matching entries appended since the last read, with their
    /// records, in file order. The header was read just before
    /// (`refresh`).
    fn read_new(
        &mut self,
        read: &Read<'_>,
        payloads: &mut Payloads,
        budget: &mut Budget,
        errors: &mut ReadErrors,
    ) -> Vec<(Candidate, Record)> {
        let mut out = Vec::new();
        let same_dir = read.last.is_some_and(|l| l.in_dir_of(&self.file));
        let mut resolved = false;
        // Rounds, until a read comes back empty or the poll stops: a read
        // gives a chunk of the list at most, and an item that can't be an
        // entry ends one (`entries_since`); once it is skipped, the entries
        // after it are read in the same poll.
        loop {
            let before = self.cursor;
            let offsets = match self.file.entries_since(&mut self.cursor, self.pos) {
                Ok(o) => o,
                // An array out of order (a stale slot, Difference 17), or
                // one that can't be read: waited for once, then reported,
                // and the file read no further while it stays so.
                Err(e) => {
                    self.stuck = self.failure(Wait::List, e, errors);
                    return out;
                }
            };
            self.stuck = false;
            if offsets.is_empty() {
                // A failed header read on an earlier poll is behind us.
                self.failed = [None; 4];
                return out;
            }
            if !resolved && !read.groups.is_empty() {
                self.resolve(read.groups, errors);
                resolved = true;
            }
            let mut stopped = false;
            for (k, &off) in offsets.iter().enumerate() {
                // Entries never overlap (journald appends): one must end
                // before the next, checked before its body is read.
                let end = offsets
                    .get(k + 1)
                    .copied()
                    .filter(|&o| self.file.plausible_entry(o))
                    .unwrap_or(u64::MAX);
                // A slot not written below n_entries, or an item that can't
                // be an entry offset: waited for once (it may be
                // mid-write), then skipped, as `EntriesRev` skips it, and a
                // bogus one reported.
                if !self.file.plausible_entry(off) {
                    if self.waited(Wait::Slot) {
                        if off != 0 {
                            errors.add(self.file.error(ReadErrorKind::Corrupt(format!(
                                "entry {} of the entry list is {off:#x}, not an entry offset; skipped",
                                self.pos
                            ))));
                        }
                        self.failed = [None; 4];
                        self.pos += 1;
                        continue;
                    }
                    stopped = true;
                    break;
                }
                let left_before = budget.left;
                match self.read_entry(read, (off, end), same_dir, payloads, &mut budget.left) {
                    Ok(c) => out.extend(c),
                    // At the limit: stop here, unmoved, for the next poll.
                    // An entry larger than the whole limit is skipped,
                    // reported.
                    Err(e) if e.is_over_limit() => {
                        if left_before < budget.limit {
                            budget.reached = true;
                            stopped = true;
                            break;
                        }
                        errors.add(ReadError {
                            kind: ReadErrorKind::TooLarge {
                                context: e.kind.to_string(),
                                limit: budget.limit,
                            },
                            path: e.path,
                        });
                        // Nothing of this file was read before it, so its
                        // part of the cache is this entry's alone: dropped
                        // with it, or each entry skipped would hold up to
                        // a limit more.
                        payloads.forget(read.file);
                        budget.left = budget.limit;
                    }
                    // A DATA object this poll already found unreadable,
                    // after its wait: skipped at once.
                    Err(e) if e.is_known_bad() => errors.add(e),
                    // Skipped once reported.
                    Err(e) => {
                        if !self.failure(Wait::Entry, e, errors) {
                            stopped = true;
                            break;
                        }
                    }
                }
                self.failed = [None; 4];
                self.pos += 1;
            }
            if stopped {
                // Stopped short of what was read: the cursor the read left
                // can be on a later array than the position, where the next
                // read couldn't start (it would walk the chain from its
                // head); the one it started from still can.
                if self.cursor.is_some_and(|c| c.base() > self.pos) {
                    self.cursor = before;
                }
                return out;
            }
        }
    }

    /// The entry at `at` (its offset, and where the next one starts) as
    /// a candidate with its record, `None` when it doesn't match or is a
    /// copy of one shown. Its fields are read within `left` bytes.
    fn read_entry(
        &mut self,
        read: &Read<'_>,
        (off, end): (u64, u64),
        same_dir: bool,
        payloads: &mut Payloads,
        left: &mut usize,
    ) -> Result<Option<(Candidate, Record)>, ReadError> {
        let e = self.file.entry_before(off, end)?;
        let location = walk::location(&self.file, &e);
        let shown = |l: &Last| seen(&location, &l.location, &l.burst, same_dir, read.boots);
        // The first entry newer than the last shown ends a new file's
        // leading copies, whether it matches or not.
        if self.copies == Copies::Leading && !read.last.is_some_and(shown) {
            self.copies = Copies::Until(self.pos);
        }
        // Where an entry already shown can be (`Copies`), one not newer than
        // the last shown is a copy: dropped before it is decoded.
        let until = match self.copies {
            Copies::Until(n) => n,
            Copies::Leading => u64::MAX,
        };
        let copy = self.pos < until && read.last.is_some_and(shown);
        if copy || !self.matches(read.groups, &e) {
            return Ok(None);
        }
        // Decoded here, so a DATA object that fails to read is retried on
        // the next poll like the entry itself. Unlike a page's decode of
        // only what is shown, the merge can still drop one of these (a
        // same-poll flush copy); that is around a flush only.
        let r = walk::record(&self.file, &e, payloads, read.file, left)?;
        let c = Candidate {
            location,
            file: read.file,
            offset: off,
            items: None,
        };
        Ok(Some((c, r)))
    }
}

/// Whether a followed entry `l` is one already shown, or older than it,
/// against `last`. Within the directory `last` came from (`same_dir`):
/// sd-journal's order, so entries journald wrote again there (systemd 249
/// repeats an entry as the next file's first when a rotation interrupts
/// it, and splits a long line into entries with equal times and hash) are
/// all shown, as journalctl shows them. From another directory: `is_old`,
/// which drops a flush's copies; a flush always crosses roots (/run to
/// /var). When `last`'s directory is unknown, `is_old`, and a copy of
/// any entry of `last`'s `burst` is old too: journald stamps a burst
/// alike, so `is_old` alone would take only `last`'s own copy for one
/// (follow-M1). Not within the directory, where entries with equal times
/// and hash are all journalctl's to show.
fn seen(l: &Cursor, last: &Cursor, burst: &Burst, same_dir: bool, boots: &BootOrder) -> bool {
    if same_dir {
        !l.order(last, boots).is_gt()
    } else {
        is_old(l, last, boots) || burst.has(l)
    }
}

/// Whether `l`, an entry of a file in `dir`, is a copy of an entry the page
/// showed past its end's newest entry (`shown`, `PageEnd`), in another
/// directory (`Copied::copied_as`): if so, that one is used up, so a second
/// copy, or a later entry that happens to match, is shown. The order of
/// `shown` doesn't matter: each is matched on its own.
fn take_copy(shown: &mut Vec<Copied>, l: &Cursor, dir: Option<&Path>) -> bool {
    match shown.iter().position(|s| s.copied_as(l, dir)) {
        Some(i) => {
            shown.swap_remove(i);
            true
        }
        None => false,
    }
}

/// Where a followed file the page didn't read goes on (journal spec,
/// "Starting a follow"): after its newest entry that `seen` takes for
/// `last` or older, walked back from its newest entry; from its start
/// without `last` or such an entry. `seen` is monotone within a file, so
/// the first such entry met ends the walk, which reads only what was
/// written after `last` and that one entry. An entry or array that can't
/// be read is passed over, so the follow's own read meets it (waited for,
/// then reported) rather than skip what lies after it.
fn first_new(file: &JournalFile, last: Option<&Last>, boots: &BootOrder) -> u64 {
    let Some(last) = last else { return 0 };
    let same_dir = last.in_dir_of(file);
    let mut entries = file.all_entries_rev();
    while let Some(r) = entries.next() {
        let Some(e) = r.ok().and_then(|off| file.entry(off).ok()) else {
            continue;
        };
        if seen(
            &walk::location(file, &e),
            &last.location,
            &last.burst,
            same_dir,
            boots,
        ) {
            return entries.index() + 1;
        }
    }
    0
}

/// Whether an entry is one already shown, or older than it: by time
/// within the boot of `last`, not by sequence number. Flushing to /var
/// copies the runtime journal's entries with the same boot, monotonic and
/// realtime timestamps and XOR hash; systemd 255 gives the copies the
/// runtime file's sequence-number id and new, higher seqnums, so
/// sd-journal's order calls them newer and `journalctl -f` 255 prints
/// them twice (follow.sh, flush-var; Difference 2). Monotonic time within
/// a boot only grows, so a copy is older than the last entry shown, or
/// equal to it. Across boots this falls back to sd-journal's order.
fn is_old(l: &Cursor, last: &Cursor, boots: &BootOrder) -> bool {
    if l.boot_id == last.boot_id {
        l.monotonic < last.monotonic
            || (l.monotonic == last.monotonic
                && l.realtime == last.realtime
                && l.xor_hash == last.xor_hash)
    } else {
        !l.order(last, boots).is_gt()
    }
}

/// Merge a poll's per-file streams, each already in file order, the way
/// sd-journal's `next_beyond_location` does (v249 to v259 sd-journal.c):
/// every file first moves past heads already shown (`seen` against the
/// last entry taken), then the smallest head by sd-journal's order with
/// the release's `boots` is taken, the earlier file on a tie. Sorting with
/// that comparator instead could panic: it isn't a total order across
/// sequence-number ids and boots (realtime fallback, clock jumps, the boot
/// table), and a head ordered before the last one taken is dropped, as
/// sd-journal drops it, not shown out of order. Why not itertools'
/// `kmerge_by`: its heap needs a transitive order and has no tie rule
/// (`walk::Merge` spells out the same loop for the page).
///
/// `burst` is the last poll's (`Last::burst`), extended by each entry
/// taken and returned; it is checked from the second head on, as the
/// first is checked against the last poll's entry in `read_entry`.
///
/// `same_dir` tells whether two candidates' files (by index) share a
/// directory. Within one, the skip is sd-journal's not-beyond rule, as
/// `journalctl -f` goes on with `sd_journal_next`. Across directories it is
/// `is_old`, which also hides a flush's copies: systemd 255's have the
/// originals' times but higher seqnums under the same seqnum id, so
/// sd-journal's order would call them newer; 249's (and the archived
/// runtime file left in /run) are under another seqnum id. Files are read
/// in sd-journal's search order (/run before /var), so the copy kept is
/// the one journalctl shows.
fn merge(
    streams: &[Vec<Candidate>],
    same_dir: impl Fn(usize, usize) -> bool,
    boots: &BootOrder,
    mut burst: Burst,
) -> (Vec<Candidate>, Burst) {
    // One position per stream; the head of stream `i` is streams[i][pos[i]].
    let mut pos = vec![0usize; streams.len()];
    let mut out: Vec<Candidate> = Vec::new();
    loop {
        if let Some(last) = out.last() {
            for (i, s) in streams.iter().enumerate() {
                while s.get(pos[i]).is_some_and(|h| {
                    seen(
                        &h.location,
                        &last.location,
                        &burst,
                        same_dir(h.file, last.file),
                        boots,
                    )
                }) {
                    pos[i] += 1;
                }
            }
        }
        let mut best: Option<usize> = None;
        for (i, s) in streams.iter().enumerate() {
            let Some(head) = s.get(pos[i]) else { continue };
            let better = best.is_none_or(|b| {
                head.location
                    .order(&streams[b][pos[b]].location, boots)
                    .is_lt()
            });
            if better {
                best = Some(i);
            }
        }
        let Some(b) = best else { return (out, burst) };
        let next = streams[b][pos[b]].clone();
        pos[b] += 1;
        burst.took(next.location);
        out.push(next);
    }
}

/// What one inotify event asks of the follow.
#[derive(Debug, PartialEq, Eq)]
enum Wake {
    /// A journal file was written to.
    Modified(PathBuf),
    /// The file set may have changed: list the directories again.
    Rescan,
    /// Nothing journal related (another file in the directory).
    Ignore,
}

/// Classify an event the way sd-journal's `process_inotify_event` does: a
/// queue overflow rescans (`process_q_overflow`); an event on a journal
/// file is a modification or, for a create, rename or delete, a rescan;
/// a directory event, a watch dropped (`IN_IGNORED`) or an unknown watch
/// rescans; other names are ignored. Positions live in the open files,
/// not in the events, so an overflow loses nothing.
fn classify(dirs: &HashMap<i32, PathBuf>, wd: i32, flags: ReadFlags, name: Option<&CStr>) -> Wake {
    if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
        return Wake::Rescan;
    }
    let (Some(dir), Some(name)) = (dirs.get(&wd), name) else {
        return Wake::Rescan;
    };
    if flags.contains(ReadFlags::ISDIR) {
        return Wake::Rescan;
    }
    let name = name.to_bytes();
    // Names as bytes, as the listing takes them (`walk::scan`).
    if !walk::is_journal_name(name) {
        return Wake::Ignore;
    }
    let p = dir.join(OsStr::from_bytes(name));
    let modified = ReadFlags::MODIFY | ReadFlags::CLOSE_WRITE;
    if !flags.is_empty() && modified.contains(flags) {
        Wake::Modified(p)
    } else {
        Wake::Rescan
    }
}

/// The directories to watch while following: those holding the files
/// `listing` names, a `Source::Directory`'s own, and for the local journal
/// both machine-id directories, or their root when one doesn't exist yet
/// (journald creates it on its first write or flush), so following doesn't
/// wait on no watch while a root exists. journalctl 259 doesn't watch a machine-id
/// directory that didn't exist when it started, and loses what is written
/// after a flush creates it (Difference 2); sb finds it through its
/// root's watch.
fn watch_dirs(roots: &Roots, listing: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = listing
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    match roots {
        Roots::Local(ids) => {
            for dir in ids {
                if dir.is_dir() {
                    dirs.push(dir.clone());
                } else if let Some(root) = dir.parent().filter(|r| r.is_dir()) {
                    dirs.push(root.to_path_buf());
                }
            }
        }
        Roots::Directory(d) => dirs.push(d.clone()),
        Roots::Files(_) => {}
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Watch every directory `roots` reads from now (`watch_dirs`), recording
/// which directory each watch is; the directories that couldn't be
/// watched, with the system's error. Adding a watch twice returns the same
/// one (inotify(7)). A directory gone between listing and watching (the
/// runtime journal after a flush) is no error: its root's watch stays,
/// so following goes on.
fn watch(
    fd: &OwnedFd,
    roots: &Roots,
    dirs: &mut HashMap<i32, PathBuf>,
) -> Vec<(PathBuf, std::io::Error)> {
    let mut failed = Vec::new();
    for d in watch_dirs(roots, &roots.list().paths) {
        let watched = inotify::add_watch(
            fd,
            &d,
            WatchFlags::MODIFY
                | WatchFlags::CREATE
                | WatchFlags::MOVED_TO
                | WatchFlags::MOVED_FROM
                | WatchFlags::DELETE
                | WatchFlags::CLOSE_WRITE,
        );
        match watched {
            Ok(wd) => {
                dirs.insert(wd, d);
            }
            Err(rustix::io::Errno::NOENT) => {}
            Err(e) => failed.push((d, e.into())),
        }
    }
    failed
}

/// The inotify read buffer: room for many events (each at most 16 bytes
/// and a `NAME_MAX` name).
const EVENTS_BUF: usize = 8192;

/// A follow of a journal (`Journal::follow`): its files kept open by
/// inode with a position each, and one inotify descriptor watching their
/// directories. `drain` gives what was written since the last call, and
/// never blocks; `wake_fd` is what to wait on between drains.
///
/// The watching follows rustix's inotify module and its example
/// (<https://docs.rs/rustix/1.1.6/rustix/fs/inotify/index.html>): one
/// descriptor created `NONBLOCK`, `add_watch` per directory, and a
/// `Reader` over a buffer read until it fails with `WOULDBLOCK`.
///
/// Waiting for new entries (journal spec, "Waiting for new entries" and
/// decision 12): the caller's wait (sb-host's `journal::FollowWait`)
/// polls `wake_fd()` beside a stop `eventfd` under `spawn_blocking`, and
/// sb-host's module docs give the loop:
/// 1. wait until `wake_fd()` is readable (or the wait is stopped);
/// 2. run `drain` under `spawn_blocking` (the `Follower` is `Send`); it
///    reads the inotify descriptor to `EAGAIN`, which empties what the
///    duplicate shows, as both share one open file description;
/// 3. while the `Batch` has `more`, drain again;
/// 4. after a batch with errors, drain once more: the drain may not have
///    read the events to `EAGAIN`;
/// 5. wait again. `poll` is level-triggered, so there is no readiness to
///    clear.
///
/// Not tokio's `AsyncFd`: tokio 1.54.1 deprecates `AsyncFd::new` as
/// unsound (<https://github.com/tokio-rs/tokio/pull/8587>), and its
/// replacement, `AsyncFd::register`, is an `unsafe fn`, which the
/// workspace forbids.
///
/// The crate itself spawns nothing and doesn't depend on tokio (spec,
/// assumption 3); its tests wait with rustix's `poll`.
///
/// Why not the `notify` crate (8.2), which keeps the same wd-to-path map
/// and turns an overflow into a rescan flag: it runs its own thread and
/// channel, where the crate spawns no thread (journal spec, assumption 3),
/// its path bookkeeping would duplicate `watch_dirs`, and it isn't in sb's
/// tree; the map and the event classification are about 30 lines.
#[derive(Debug)]
pub struct Follower {
    follow: Follow,
    groups: Vec<Group>,
    roots: Roots,
    inotify: OwnedFd,
    /// Each watch's directory.
    dirs: HashMap<i32, PathBuf>,
    /// Journal files modified that a rescan didn't take (another file in a
    /// watched directory with `Source::Files`): they don't rescan again
    /// until the directory itself changes.
    ignored: Vec<PathBuf>,
    /// How many inotify queue overflows (`IN_Q_OVERFLOW`) the drains read:
    /// the journal matrix's overflow scenario checks it happened
    /// (crates/journal/tests/follow.sh, through the example's line).
    #[cfg(feature = "testing")]
    overflows: u64,
}

impl Follower {
    /// How many inotify queue overflows its drains have read
    /// (`testing`): the journal matrix's overflow scenario checks one came.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// `Journal::follow`: the watches first, so nothing written once the
    /// files are open waits for a later event, then the files, positioned
    /// from `from` (`Follow::start`), and the first batch, read as a drain
    /// reads. The walk back of a file the page didn't read drops its read
    /// errors: what it can't read there it passes over, and the batch's own
    /// read meets and reports it. The errors opening the files come with
    /// the first batch.
    pub(crate) fn start(
        journal: &Journal,
        q: Query,
        from: &PageEnd,
        limits: Limits,
    ) -> Result<(Self, Batch), OpenError> {
        // Non-blocking, so `drain` reads it to `EAGAIN` and never waits
        // (rustix's inotify example); close-on-exec, so no child of the
        // caller inherits it.
        let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)
            .map_err(|e| OpenError::Inotify { source: e.into() })?;
        let mut dirs = HashMap::new();
        if let Some((path, source)) = watch(&inotify, &journal.roots, &mut dirs)
            .into_iter()
            .next()
        {
            return Err(OpenError::Watch { path, source });
        }
        // With no watch, no event could ever make the wake descriptor
        // readable: refused rather than waited on for ever.
        if dirs.is_empty() {
            return Err(OpenError::NothingToWatch);
        }
        let mut errors = ReadErrors::default();
        let files = walk::open_listed(
            || journal.list(),
            &journal.opener,
            limits.output(),
            &mut errors,
        );
        let mut follow = Follow::start(
            files,
            from,
            journal.opener.clone(),
            journal.release.boot_rule(),
            errors.shown,
        );
        let groups = q.into_groups();
        let batch = follow.poll(&groups, limits.output());
        let follower = Self {
            follow,
            groups,
            roots: journal.roots.clone(),
            inotify,
            dirs,
            ignored: Vec::new(),
            #[cfg(feature = "testing")]
            overflows: 0,
        };
        Ok((follower, batch))
    }

    /// A duplicate of the follow's inotify descriptor, for the caller's
    /// readiness wait (see `Follower`): readable once a watched directory
    /// has an event `drain` hasn't read. It is close-on-exec (rustix's
    /// `fcntl_dupfd_cloexec`, `F_DUPFD_CLOEXEC`,
    /// <https://docs.rs/rustix/1.1.6/rustix/io/fn.fcntl_dupfd_cloexec.html>),
    /// and non-blocking as the follow's own is: `O_NONBLOCK` belongs to the
    /// open file description the two share (fcntl(2)), and so does the
    /// event queue `drain` empties.
    ///
    /// # Errors
    ///
    /// The system's, when the descriptor can't be duplicated (`EMFILE`
    /// past the process's descriptor limit).
    pub fn wake_fd(&self) -> std::io::Result<OwnedFd> {
        Ok(rustix::io::fcntl_dupfd_cloexec(&self.inotify, 0)?)
    }

    /// The matching entries written since the last drain (or the start).
    ///
    /// They come oldest first, with what couldn't be read. It never
    /// blocks: it reads every event queued on the journal's directories (a
    /// write, a rotation, a vacuum, a flush) until the descriptor has none
    /// left (`EAGAIN`), so a burst of writes costs one read per file, not
    /// one per event, and the wake descriptor is no longer readable after
    /// it. Every drain reads every open file; the events only decide
    /// whether to list the directories again first. With no event, a drain
    /// is a header read per file and gives an empty batch.
    ///
    /// Each file reads at most `limits`' output limit per drain: one that
    /// stops at an entry that doesn't fit goes on from there at the next
    /// drain (`Batch::more`), and an entry larger than the whole limit is
    /// skipped and reported (Difference 5).
    /// Unreadable entries, slots and headers are waited for one drain
    /// (journald may be writing them), then reported once and skipped; a
    /// file whose entry list is out of order stops there (Difference 17).
    #[must_use]
    pub fn drain(&mut self, limits: &Limits) -> Batch {
        let mut changed: Vec<PathBuf> = Vec::new();
        let mut rescan = false;
        let mut buf = [MaybeUninit::<u8>::uninit(); EVENTS_BUF];
        let mut reader = inotify::Reader::new(&self.inotify, &mut buf);
        loop {
            match reader.next() {
                Ok(e) => {
                    #[cfg(feature = "testing")]
                    if e.events().contains(ReadFlags::QUEUE_OVERFLOW) {
                        self.overflows += 1;
                    }
                    match classify(&self.dirs, e.wd(), e.events(), e.file_name()) {
                        Wake::Modified(p) => {
                            if !changed.contains(&p) {
                                changed.push(p);
                            }
                        }
                        Wake::Rescan => rescan = true,
                        Wake::Ignore => {}
                    }
                }
                // Every queued event read (rustix's example stops here).
                Err(rustix::io::Errno::WOULDBLOCK) => break,
                Err(rustix::io::Errno::INTR) => {}
                // The events are lost: list the directories again, as for
                // an overflow, and report it.
                Err(e) => {
                    self.follow
                        .pending
                        .push(ReadError::of_page(ReadErrorKind::Io {
                            context: "read the follow's inotify events".to_owned(),
                            source: e.into(),
                        }));
                    rescan = true;
                    break;
                }
            }
        }
        self.wake(&changed, rescan);
        self.follow.poll(&self.groups, limits.output())
    }

    /// Act on one drain's events: list the directories again when the file
    /// set may have changed, or when a modified journal file isn't open
    /// (created before its event was read, or not openable yet when it
    /// was).
    fn wake(&mut self, changed: &[PathBuf], mut rescan: bool) {
        if rescan {
            self.ignored.clear();
        }
        let follow = &self.follow;
        let ignored = &self.ignored;
        let unknown =
            |p: &PathBuf| !follow.has(p) && (follow.is_unopened(p) || !ignored.contains(p));
        if changed.iter().any(unknown) {
            rescan = true;
        }
        if !rescan {
            return;
        }
        // A directory may have appeared (journald creates the machine-id
        // directory on its first write or flush): watched from now on.
        for (path, source) in watch(&self.inotify, &self.roots, &mut self.dirs) {
            self.follow.pending.push(ReadError {
                path: Some(path),
                kind: ReadErrorKind::Io {
                    context: "watch the directory".to_owned(),
                    source,
                },
            });
        }
        let roots = &self.roots;
        self.follow.rescan_listed(|| roots.list());
        for p in changed {
            if !self.follow.has(p) && !self.follow.is_unopened(p) && !self.ignored.contains(p) {
                self.ignored.push(p.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests;
