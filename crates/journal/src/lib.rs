//! sb's own read-only reader of systemd's journal files: pread only, pure
//! Rust, exact against each supported release's journalctl except the
//! differences the journal spec lists (docs/specs/journal.md). Why sb owns
//! the reader rather than using a crate or a `journalctl` child:
//! docs/decisions/ADR-013-own-journal-reader.md.
//!
//! A [`Journal`] names a [`Source`]; [`Journal::page`] reads the newest
//! entries matching a [`Query`], or the page before or after a [`Cursor`],
//! as [`Record`]s holding raw bytes; [`Journal::follow`] goes on from a
//! page's [`PageEnd`], giving a [`Follower`] and what was written since as
//! its first [`Batch`]. [`Follower::drain`] then reads what came next,
//! without blocking, whenever [`Follower::wake_fd`] is readable.

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// One declaration each, not a `pub` and a private one under opposite
// `cfg`s: cargo-mutants walks every `mod` without evaluating `cfg`, so two
// declarations made it test each of file.rs's mutants twice.
mod boots;
mod file;
mod follow;
mod forward;
mod hash;
mod open;
mod rules;
#[cfg(feature = "testing")]
pub mod testing;
mod walk;

use boots::BootOrder;
use file::{Entry, JournalFile};

// A new public item here or below is also named in sb-host's re-export
// (crates/host/src/journal.rs), sb's only way to reach this crate.
pub use follow::Follower;

pub use rules::{
    BootRule, FieldName, QUERY_GROUPS_MAX, Query, QueryError, RELEASES, Release, ReleaseError, Uid,
    UnitName, UnitRule,
};

/// The output limit's default, our own bound on the payload bytes one
/// query reads and decodes, not a journald value: a corrupt file can give
/// each entry a decompression bomb, or an entry listing one object
/// millions of times, and the records are held for output. Failed reads
/// spend it too, so it bounds work as well as memory. 256 MiB is far above
/// an `sb logs` page (500 entries are typically well under a MiB). It is
/// below journald's `ENTRY_SIZE_MAX` (770 MiB), so it also bounds one entry:
/// only an entry carrying a coredump stored in the journal comes near it,
/// and it is left out with the limit reported, where journalctl would
/// print it (journal spec, Difference 5).
const OUTPUT_DEFAULT: usize = 256 << 20;

/// The bytes of payload one query (a page, or one file's share of a
/// follow's wake) may read and decode. A page also holds at most this many
/// bytes of candidate entries before it decodes the ones it shows. A limit
/// below one candidate's size holds none: such a page shows nothing and
/// reports the held limit. An entry listing more items than the limit
/// could show (each field shown spends some of it) is refused before its
/// body is read, so one entry's size can't cost more memory than the
/// limit allows (Difference 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    output: usize,
}

impl Default for Limits {
    /// 256 MiB.
    fn default() -> Self {
        Self {
            output: OUTPUT_DEFAULT,
        }
    }
}

impl Limits {
    /// An output limit of `bytes`, capped at the journal format's own
    /// limit on one DATA object, systemd's `DATA_SIZE_MAX` (768 MiB): a
    /// larger payload is corruption or a bomb whatever the limit.
    #[must_use]
    pub fn with_output(bytes: usize) -> Self {
        Self {
            output: bytes.min(file::DATA_SIZE_MAX),
        }
    }

    /// The output limit in bytes.
    #[must_use]
    pub fn output(&self) -> usize {
        self.output
    }
}

/// A payload larger than the caller allowed. Not corruption by itself: a
/// lookup reads a candidate only as far as the value it looks for, and a
/// query stops once its output limit is spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("payload over its limit of {limit} bytes")]
pub struct OverLimit {
    /// The bytes the read was allowed.
    pub limit: usize,
}

/// An entry lists a DATA object this query already failed to read: a
/// definitive error, not one to wait for, since the object had its read
/// (and, following, its wait) already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("more entries list data {item:#x}, which can't be read; left out too")]
pub struct KnownBad {
    /// The DATA object's offset in its file.
    pub item: u64,
}

/// What went wrong reading a journal, or what a page left out. The file,
/// when there is one, is the `ReadError`'s, so no message here names it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadErrorKind {
    /// A payload over the read's limit (`OverLimit`), with where it was
    /// met (for example `data 0x1f8: zstd`).
    #[error("{}", prefixed(context, over))]
    OverLimit {
        /// Where the payload was met; empty when nothing more is known.
        context: String,
        /// The limit the payload went over.
        over: OverLimit,
    },
    /// A DATA object this query already failed to read (`KnownBad`).
    #[error(transparent)]
    KnownBad(#[from] KnownBad),
    /// The file's content breaks the format: a bad offset, size, link,
    /// header or compressed payload.
    #[error("{0}")]
    Corrupt(String),
    /// The system refused a read.
    #[error("{context}")]
    Io {
        /// What was being read.
        context: String,
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// An entry larger than the whole output limit, met before anything
    /// else was read: left out, and the page goes on past it (Difference
    /// 5).
    #[error("{context}: an entry larger than the output limit of {limit} bytes, left out")]
    TooLarge {
        /// The read that went over (an `OverLimit`'s message).
        context: String,
        /// The output limit.
        limit: usize,
    },
    /// The output limit ended the page at an entry that didn't fit, after
    /// others were read: the older entries are left out, with no gap
    /// (Difference 5). No file: the limit is the page's.
    #[error("output limit of {limit} bytes reached; {left_out} older entries left out")]
    OutputLimit {
        /// The output limit.
        limit: usize,
        /// The entries chosen but not read.
        left_out: usize,
    },
    /// The page held as many candidate entries as its limit allows; the
    /// older ones are left out. No file: the limit is the page's.
    #[error("limit of held entries reached; older entries left out")]
    HeldLimit,
    /// `OutputLimit` for a forward page (`Position::After`), which reads
    /// its entries oldest first: the newer entries are left out, with no gap
    /// after the cursor.
    #[error("output limit of {limit} bytes reached; {left_out} newer entries left out")]
    OutputLimitNewer {
        /// The output limit.
        limit: usize,
        /// The entries chosen but not read.
        left_out: usize,
    },
    /// `HeldLimit` for a forward page: it held fewer entries than asked
    /// for, the oldest after the cursor, and the newer ones are left out.
    #[error("limit of held entries reached; newer entries left out")]
    HeldLimitNewer,
    /// A journal file that is a symlink, which isn't followed (security
    /// audit L2; sd-journal follows it: Difference 4). Its directory may be
    /// one: directories are followed.
    #[error("a symlink, not followed (only directories are)")]
    Symlink,
    /// A journal file's name on something other than a regular file (a
    /// FIFO, a device), refused so no read can block.
    #[error("not a regular file")]
    NotRegular,
    /// The journal's file list changed every time it was read again after
    /// opening (rotations in a row). No file: the list is the source's.
    #[error("the journal's file list kept changing while it was opened; entries may be missing")]
    ListChanging,
}

/// `context: what`, or `what` alone without a context.
fn prefixed(context: &str, what: &dyn fmt::Display) -> String {
    if context.is_empty() {
        what.to_string()
    } else {
        format!("{context}: {what}")
    }
}

/// An error reading a journal: the file, when it is about one, and what
/// went wrong.
///
/// `Display` writes the path escaped (`escaped`), so control
/// bytes in a file name can't reach a terminal (security audit L5). No
/// message carries a field's name or value.
///
/// `Display` gives the file and the context only. For `ReadErrorKind::Io`
/// the system's error is not in it but is the `source()`, so callers
/// render the whole chain (anyhow's `{:#}`, or walking `source()`) to show
/// it.
#[derive(Debug)]
pub struct ReadError {
    path: Option<PathBuf>,
    kind: ReadErrorKind,
}

impl ReadError {
    /// An error about no one file: the page's own limits, the file list.
    fn of_page(kind: ReadErrorKind) -> Self {
        Self { path: None, kind }
    }

    /// The file the error is about; `None` for one about the page as a
    /// whole (`OutputLimit`, `HeldLimit`, `ListChanging`).
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What went wrong, for the details a kind carries (an `Io` error's
    /// context, an `OverLimit`'s limit). To branch on the kind, use the
    /// `is_*` helpers: `ReadErrorKind` is `#[non_exhaustive]` and may gain
    /// kinds a caller can't handle.
    #[must_use]
    pub fn kind(&self) -> &ReadErrorKind {
        &self.kind
    }

    // The `is_*` helpers follow M-ERRORS-CANONICAL-STRUCTS
    // (https://microsoft.github.io/rust-guidelines/guidelines/libs/ux/#M-ERRORS-CANONICAL-STRUCTS):
    // callers branch on what they can handle without matching every kind
    // (maintainer, 2026-11-11, journal Checkpoint A). `kind()` stays public
    // for the fields.

    /// A payload over the read's limit (`ReadErrorKind::OverLimit`): the
    /// object may be fine, only larger than this read allows. Not the
    /// limits that end a page (`OutputLimit`, `HeldLimit` and their
    /// `Newer` forms) nor `TooLarge`.
    #[must_use]
    pub fn is_over_limit(&self) -> bool {
        matches!(self.kind, ReadErrorKind::OverLimit { .. })
    }

    /// An entry listing a DATA object this query already failed to read
    /// (`ReadErrorKind::KnownBad`): definitive, not one to wait for.
    #[must_use]
    pub fn is_known_bad(&self) -> bool {
        matches!(self.kind, ReadErrorKind::KnownBad(_))
    }

    /// The system refused a read (`ReadErrorKind::Io`); the system's error
    /// is the `source()`.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(self.kind, ReadErrorKind::Io { .. })
    }

    /// An entry larger than the whole output limit, left out
    /// (`ReadErrorKind::TooLarge`, Difference 5).
    #[must_use]
    pub fn is_too_large(&self) -> bool {
        matches!(self.kind, ReadErrorKind::TooLarge { .. })
    }

    /// A journal file that is a symlink, not followed
    /// (`ReadErrorKind::Symlink`, Difference 4).
    #[must_use]
    pub fn is_symlink(&self) -> bool {
        matches!(self.kind, ReadErrorKind::Symlink)
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", escaped(path), self.kind),
            None => write!(f, "{}", self.kind),
        }
    }
}

impl std::error::Error for ReadError {
    /// The kind's own source (the system's error for `Io`): the kind's
    /// message is already part of this error's.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(&self.kind)
    }
}

/// The errors of one page: the first ten distinct read errors in full,
/// then a count of the further ones, so a badly broken file can't flood
/// the output or grow the list without bound. Errors opening or listing
/// files are one per file and shown outside that cap.
#[derive(Debug, Default)]
pub struct ReadErrors {
    /// The errors shown, in the order they were met.
    pub shown: Vec<ReadError>,
    /// The read errors past the first ten distinct ones.
    pub omitted: usize,
    /// The shown errors' text with their sources: what "distinct" compares.
    keys: HashSet<String>,
    /// The shown errors under the cap (not open or listing errors).
    capped: usize,
}

impl ReadErrors {
    /// Read errors shown in full.
    pub const SHOWN: usize = 10;

    /// A read error: shown if it is new and fewer than ten are, else
    /// counted.
    fn add(&mut self, e: ReadError) {
        let key = key(&e);
        if self.keys.contains(&key) {
            return;
        }
        if self.capped < Self::SHOWN {
            self.capped += 1;
            self.keys.insert(key);
            self.shown.push(e);
        } else {
            self.omitted += 1;
        }
    }

    /// `other`'s read errors, as if each had been added here.
    pub(crate) fn absorb(&mut self, other: ReadErrors) {
        for e in other.shown {
            self.add(e);
        }
        self.omitted += other.omitted;
    }

    /// An error opening or listing a file: shown, outside the cap.
    fn add_open(&mut self, e: ReadError) {
        // A set, so many files failing to open (one each) cost a lookup
        // apiece, not a scan of every error before them.
        if self.keys.insert(key(&e)) {
            self.shown.push(e);
        }
    }

    /// No error shown or omitted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty() && self.omitted == 0
    }
}

/// An error's message and its sources' messages: two errors are the same
/// when all of it is. Why not std's `Error::sources`: it is unstable
/// (`error_iter`).
fn key(e: &ReadError) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    text
}

/// Where a journal's pages read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    /// The local machine's journal, as journalctl reads it by default
    /// (`SD_JOURNAL_LOCAL_ONLY`): /run/log/journal/MACHINE-ID, then
    /// /var/log/journal/MACHINE-ID, in sd-journal's search order, which
    /// decides which copy of a flushed entry is shown.
    Local,
    /// A directory's `*.journal` and `*.journal~` files and those of its
    /// machine-id subdirectories, as `journalctl -D` reads them.
    Directory(PathBuf),
    /// These files, in this order, as `journalctl --file` reads them.
    Files(Vec<PathBuf>),
}

/// Where a page is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Position {
    /// The newest entries.
    Tail,
    /// The oldest entries: each file's matching entries from their lists'
    /// heads, merged forward as `After` merges them (the log viewer's
    /// Home). A scan from `Head` is every entry, newest first, as from
    /// `Tail`.
    Head,
    /// The entries before this one, which isn't shown.
    Before(Cursor),
    /// The entries after this one, which isn't shown.
    After(Cursor),
    /// The entries before this one, and this one: a page that ends with
    /// it, as `Before` reads them (the log viewer's jump to a match reads
    /// this and `After`).
    AtOrBefore(Cursor),
}

/// A page of entries, oldest first, and what went wrong reading it.
/// Built by `Journal::page` only: more fields can come.
///
/// `more_older` and `more_newer` are exact for the files as the page read
/// them: whether a *matching* entry lies beyond the entries it chose and
/// reached (`oldest_chosen` to `newest_chosen`), older or newer, even when
/// the next entry in the file doesn't match. One the output limit left out
/// counts, with its error in `errors`: a page from `oldest_chosen` or
/// `newest_chosen` meets it again. One the page reached but couldn't show
/// (unreadable, or alone over the limit) is reported in `errors` and
/// doesn't count: a page from `oldest_chosen` or `newest_chosen` steps
/// past it, so a page of entries that can't be shown can still be paged
/// past, and a tail whose newest entry can't be shown isn't `more_newer`. With nothing chosen, they say
/// whether a matching entry lies older or newer than the position (for
/// `Tail`, older is whether anything matched at all). Entries written after
/// the page are not known to it: a follow from `end` reads them.
#[derive(Debug)]
#[non_exhaustive]
pub struct Page {
    /// The entries, oldest first.
    pub records: Vec<Record>,
    /// A matching entry is older than `oldest_chosen` (see above).
    pub more_older: bool,
    /// A matching entry is newer than `newest_chosen` (see above).
    pub more_newer: bool,
    /// The oldest entry the page chose and reached, shown or not.
    ///
    /// An unreadable one, or one alone over the limit, is reported in
    /// `errors`; `None` when the page chose none. `Position::Before` from
    /// it is the page before this one, past the entries it couldn't show.
    pub oldest_chosen: Option<Cursor>,
    /// The newest entry the page chose and reached, shown or not.
    ///
    /// `None` when the page chose none. `Position::After` from it is the
    /// page after this one, past the entries it couldn't show.
    pub newest_chosen: Option<Cursor>,
    /// Where the page ended, for a follow to start from (journal spec,
    /// "Starting a follow"); it exists even when the page matched nothing.
    pub end: PageEnd,
    /// What couldn't be read, and what the limits left out.
    pub errors: ReadErrors,
}

/// Where a page ended: each file it read, by device and inode (and the
/// header's file id), with the entry count it read up to, and the newest
/// entry in those files, matching or not, with that entry's directory.
/// Opaque: a follow starts from it. Two ends are equal when the page read
/// the same files at the same counts and the same newest entry, and showed
/// the same entries past it.
///
/// Those entries, which a filtered page showed past the newest entry its
/// first header reads gave (written during the page), are kept by what a
/// flush copy keeps of them: boot id, monotonic and realtime stamps and XOR
/// hash. The follow drops one copy of each from a file the page didn't
/// read, so a flush to a new /var file between the page and the follow
/// doesn't show them again (journal spec decision 13).
///
/// The count is the header's when the page was unfiltered, or the file is
/// sealed; a filtered page reads the header again after its lookups and
/// holds that count, having examined every entry below it (journal spec
/// decision 13). So a page plus the follow from its end gives every entry
/// once.
///
/// It is the journal's end, not the page's: a follow from it starts after
/// the newest entries the files held, wherever the page was. A follow from
/// a `Before` page, or from a page its limits stopped, skips the entries
/// between the page's last record and the end.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageEnd {
    files: Vec<FileEnd>,
    newest: Option<(Cursor, Option<PathBuf>)>,
    /// The entries the page showed past `newest`, oldest first.
    shown: Vec<Copied>,
}

/// What a flush copy keeps of an entry (journal-file.c
/// `journal_file_copy_entry`: the boot id and both times, the XOR hash
/// computed again from the same payloads; docs/platform-notes/
/// systemd-journal.md, "Flush"), and the directory of the file the page
/// showed it from: how the follow knows a copy of an entry the page
/// showed. The seqnum isn't kept: 255 numbers the copies anew. A copy is
/// in another directory (a flush goes from /run to /var); an entry with the
/// same identity in the same directory is 249's rotation repeat, which
/// journalctl shows too.
///
/// The identity matches the copy unless the original held a duplicate
/// `FIELD=value` (the copy drops duplicate items on 255 and later and on
/// 22.04's 249.11, so its XOR hash differs) or a DATA object the copy
/// skips as bad. Such a copy isn't matched, and is shown again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Copied {
    boot_id: [u8; 16],
    monotonic: u64,
    realtime: u64,
    xor_hash: u64,
    dir: Option<PathBuf>,
}

impl Copied {
    pub(crate) fn of(c: &Cursor, dir: Option<&Path>) -> Self {
        Self {
            boot_id: c.boot_id,
            monotonic: c.monotonic,
            realtime: c.realtime,
            xor_hash: c.xor_hash,
            dir: dir.map(Path::to_path_buf),
        }
    }

    /// Whether `l`, an entry of a file in `dir`, is a copy of this one.
    pub(crate) fn copied_as(&self, l: &Cursor, dir: Option<&Path>) -> bool {
        self.boot_id == l.boot_id
            && self.monotonic == l.monotonic
            && self.realtime == l.realtime
            && self.xor_hash == l.xor_hash
            && self.dir.as_deref() != dir
    }
}

/// One file of a `PageEnd`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileEnd {
    inode: (u64, u64),
    /// The header's file id: with the inode, what tells the file from a
    /// new one journald made at the same inode once this one was freed.
    file_id: [u8; 16],
    n_entries: u64,
}

/// A journal that can't be read at all. Files that fail to open on a later
/// page are errors of that page, not an `OpenError`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The machine id couldn't be read (`Source::Local`).
    #[error("read {}", escaped(.path))]
    MachineId {
        /// The machine-id file.
        path: PathBuf,
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// The machine id isn't one: not 32 hex digits, or all zeros (security
    /// audit L1). A journal isn't looked for under it.
    #[error("{}not a machine id (32 hex digits, not all zero)", file_prefix(.path.as_deref()))]
    InvalidMachineId {
        /// The machine-id file it was read from; `None` from
        /// `MachineId::parse`.
        path: Option<PathBuf>,
    },
    /// The directory couldn't be read (`Source::Directory`).
    #[error("read the journal directory {}", escaped(.path))]
    Directory {
        /// The directory.
        path: PathBuf,
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// A follow couldn't get its inotify instance (`Journal::follow`).
    #[error("create the follow's inotify instance")]
    Inotify {
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// A follow couldn't watch one of the journal's directories
    /// (`Journal::follow`): it would wait on it for ever.
    #[error("watch the journal directory {}", escaped(.path))]
    Watch {
        /// The directory.
        path: PathBuf,
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// A follow found no directory to watch (`Journal::follow`): neither
    /// local journal root exists, or no file given has a directory. No
    /// event could ever wake it, so its wake descriptor would never become
    /// readable.
    #[error("no journal directory to watch: a follow would never wake")]
    NothingToWatch,
}

/// A machine's id, as `/etc/machine-id` holds it: 32 hex digits, not all
/// zero. sd-journal looks for the local journal under it (security audit
/// L1: an id read from the file is checked before it is joined into a
/// path). `Display` writes the digits in lower case, the name journald gives
/// the journal's directory.
///
/// systemd v255 reads the file with `id128_read_fd`
/// (src/libsystemd/sd-id128/id128-util.c, `ID128_FORMAT_PLAIN |
/// ID128_REFUSE_NULL` from `sd_id128_get_machine` in sd-id128.c): 32
/// characters, optionally one newline, parsed by `sd_id128_from_string`,
/// whose `unhexchar` (src/basic/hexdecoct.c) takes `a-f` and `A-F`; a null
/// id is `-ENOMEDIUM`. journald names the directory `SERVER_MACHINE_ID`
/// (src/journal/journald-server.h), the id `server_cache_machine_id`
/// (journald-server.c) wrote with `sd_id128_to_string`, whose `hexchar`
/// writes lower case. machine-id(5) asks for lower case, but systemd reads
/// either, and so does sb.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MachineId([u8; 16]);

impl MachineId {
    /// The id in `text`: exactly 32 hex digits in either case, not all zero
    /// (systemd refuses a null machine id). No newline: the file's one is
    /// taken off by the reader. A GUID's dashes, which
    /// `sd_id128_from_string` also takes, are refused, as `id128_read_fd`
    /// refuses them in a plain-format file (36 characters).
    ///
    /// # Errors
    ///
    /// `OpenError::InvalidMachineId`, with no path.
    pub fn parse(text: &str) -> Result<Self, OpenError> {
        Self::from_hex(text.as_bytes())
            .map(Self)
            .ok_or(OpenError::InvalidMachineId { path: None })
    }

    /// The id `digits` spell: exactly 32 hex digits in either case, not
    /// all zero, as `parse` and as sd-journal's `id128_from_string_nonzero`
    /// read them (a tail entry's `_MACHINE_ID=` value, file.rs).
    fn from_hex(digits: &[u8]) -> Option<[u8; 16]> {
        let mut id = [0u8; 16];
        // <https://docs.rs/hex/0.4.3/hex/fn.decode_to_slice.html>: exactly
        // 32 digits, of either case as `unhexchar` takes them, fill the 16
        // bytes.
        (hex::decode_to_slice(digits, &mut id).is_ok() && id != [0; 16]).then_some(id)
    }
}

impl fmt::Display for MachineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", file::HexId(&self.0))
    }
}

/// `path` on one line, escaped character by character as
/// `char::escape_debug` does
/// (<https://doc.rust-lang.org/std/primitive.char.html#method.escape_debug>),
/// so control bytes in a file name can't reach a terminal (security audit
/// L5), except that a combining mark stays with its base character: one
/// right after a character shown as itself goes out as itself, as
/// sb-cli-core's escaper keeps it (plan decision 40). A mark at the start
/// or after an escaped character is escaped, and so is an invisible one
/// (a variation selector, a joiner). sb-journal depends on no sb crate, so
/// it holds its own copy of the rule.
///
/// Why not std's `str::escape_debug`: Rust 1.100 escapes every grapheme
/// extender (<https://github.com/rust-lang/rust/pull/158303>), which
/// would show an NFD name as `Ame\u{301}lie`. Unicode's `Grapheme_Extend`
/// and `Default_Ignorable_Code_Point` come from ICU4X, as std's own test is
/// private; its data can know marks newer than std's tables
/// (<https://docs.rs/icu_properties/2.4.0/icu_properties/props/struct.GraphemeExtend.html>).
fn escaped(path: &Path) -> String {
    use icu_properties::CodePointSetData;
    use icu_properties::props::{DefaultIgnorableCodePoint, GraphemeExtend};
    let path = path.to_string_lossy();
    let mut out = String::with_capacity(path.len());
    // Whether the last character went out as itself, a base a mark keeps.
    let mut base = false;
    for c in path.chars() {
        if base
            && CodePointSetData::new::<GraphemeExtend>().contains(c)
            && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
        {
            out.push(c);
        } else {
            let shown = c.escape_debug();
            base = shown.len() == 1;
            out.extend(shown);
        }
    }
    out
}

/// `PATH: `, escaped, or nothing without a path.
fn file_prefix(path: Option<&Path>) -> String {
    path.map_or_default(|p| format!("{}: ", escaped(p)))
}

/// The files a journal's pages read, found again on every page.
#[derive(Debug, Clone)]
enum Roots {
    /// The local journal's directories, in search order; either may be
    /// missing.
    Local([PathBuf; 2]),
    Directory(PathBuf),
    Files(Vec<PathBuf>),
}

/// A source to read pages from. It holds no descriptors: every page lists
/// the files and opens them again, and closes them before it returns, so
/// a rotation or vacuum between pages is seen by the next one. That also
/// makes it `Send + Sync`, which a file's reader (keeping its arena limit
/// in a `Cell`) is not.
#[derive(Debug)]
pub struct Journal {
    roots: Roots,
    opener: open::Opener,
    /// The release whose journalctl the pages match: its order between
    /// boots (`Release::boot_rule`).
    release: Release,
}

impl Journal {
    /// Checks the source: the machine id for `Source::Local`, the directory
    /// for `Source::Directory`. A machine id that isn't 32 hex digits, or is
    /// all zeros, is refused (`OpenError::InvalidMachineId`): no journal is
    /// looked for under it.
    ///
    /// The pages match `release`'s journalctl where releases differ in
    /// reading, not matching: its order between entries of different boots
    /// (`Release::boot_rule`, journal spec decision 11). For every source,
    /// `Directory` and `Files` too, it is the release the caller passes:
    /// sb-host's, the host's own. [`Journal::unit_query`] builds a unit
    /// query with that release; one built with `Query::unit` must be given
    /// the same release, as nothing checks that the two agree.
    ///
    /// # Errors
    ///
    /// `OpenError` for a source that can't be read at all.
    pub fn open(source: Source, release: &Release) -> Result<Self, OpenError> {
        Self::open_on(source, release, &open::Host::default())
    }

    /// `open`, with `Source::Local`'s machine-id file and roots from `host`
    /// (`testing::open_on` injects them).
    fn open_on(source: Source, release: &Release, host: &open::Host) -> Result<Self, OpenError> {
        let roots = match source {
            Source::Local => Roots::Local(local_dirs(host)?),
            Source::Directory(path) => match std::fs::read_dir(&path) {
                Ok(_) => Roots::Directory(path),
                Err(source) => return Err(OpenError::Directory { path, source }),
            },
            Source::Files(paths) => Roots::Files(paths),
        };
        Ok(Self {
            roots,
            opener: open::Opener::default(),
            release: *release,
        })
    }

    /// journalctl's `-u` for the release and source this journal was
    /// opened with: [`Query::unit`] without passing them again (journal
    /// spec, page-L5). `coredump_uid` is the systemd-coredump user's uid
    /// if it resolves (sb-host's lookup).
    ///
    /// The follow rule stays the caller's: a [`Journal::follow`]'s `from`
    /// is the `end` of a page of the same query, so a source keeps one
    /// query for its pages and its follow.
    #[must_use]
    pub fn unit_query(&self, unit: &UnitName, coredump_uid: Option<Uid>) -> Query {
        Query::unit(&self.release, unit, coredump_uid, &self.roots.source())
    }

    /// The `n` matching entries at `at`, oldest first: the newest ones
    /// (`Position::Tail`), as `journalctl -n` finds them, or those just
    /// before or just after a cursor.
    ///
    /// Every call lists the files, opens them (safely: a symlinked journal
    /// file or one that isn't a regular file is an error of the page, one
    /// per file) and lists them again, and closes them before it returns.
    /// So a rotation or vacuum between pages is seen by the next one, and
    /// an `Io` error in `errors` from a file cut short while the page read
    /// it is gone from the next page, which reads the file's header again.
    ///
    /// On a journal being written, a filtered page reads each unsealed
    /// file's header a second time after its lookups and also shows the
    /// matching entries that read counts which their lists hold by then,
    /// so its `end` covers every entry it could have shown and the follow
    /// from it repeats and loses none (journal spec decision 13). A newest
    /// entry not linked yet is left to the follow. The page stops at that
    /// count: entries written after it come with the follow.
    ///
    /// Entries of different boots that no sequence number orders are
    /// ordered as the release's journalctl orders them (decision 11): on
    /// 22.04 by realtime; on 24.04 and 26.04 first by each boot's newest
    /// file's tail realtime (sd-journal's `compare_boot_ids`), a table built
    /// from every file the page opened.
    ///
    /// The cost: `Tail` reads the newest entries; `Before` also reads every
    /// entry newer than the cursor that the query's rarest term lists
    /// (journal spec, success criterion 5). `After` reads forward from where
    /// journalctl 259's seek lands (decision 10): a bisect per value of the
    /// query, O(log n) preads, at any depth. It reads its entries oldest
    /// first, so its limits leave out the newer end (`OutputLimitNewer`,
    /// `HeldLimitNewer`), and the next `After` from the page's
    /// `newest_chosen` goes on from there. On 24.04 and 26.04 a file of more than one boot,
    /// or of one the boot table orders against the cursor's, is sought per
    /// boot, so a forward page is the entries after the cursor in the
    /// release's order, each once, even where two boots' clocks overlap;
    /// journalctl's seek, by one key per file, can pass an entry or show
    /// the cursor's own one there (decision 11, Difference 20). The order
    /// isn't transitive, though: where it cycles (a boot in no file's tail
    /// whose realtime falls between two boots the table orders), paging
    /// forward one page after another cycles too, and a caller paging on
    /// should stop at a cursor it has shown. The entry after a vanished or
    /// non-matching cursor isn't dropped (Difference 18). Every
    /// page also reads each file's newest entry, for its `end`: an archived
    /// file's where its header names it, any other's at the end of its main
    /// list (`walk::lasts`). On 24.04 and 26.04 the boot table reuses it,
    /// and reads one more entry only for a file whose header names another
    /// tail (journald before 254, a corrupt file, or one written to between
    /// the page's reads). On 26.04, with two boots or more in the table, it
    /// also reads each boot's newest file's tail entry's items, one pread
    /// each, up to its `_MACHINE_ID=` (all of them without one). A filtered
    /// page's second header read costs, per unsealed file, the header, one
    /// pread per array of the main list up to the newest counted entry (about
    /// log2 of the count), that entry's item and the entry, then each value
    /// looked up again and, for an entry that carries it, its list bisected
    /// (O(log n) preads): 18 on `crafted::journal(200)`, more when entries
    /// were written during the page.
    #[must_use]
    pub fn page(&self, q: &Query, at: &Position, n: usize, limits: &Limits) -> Page {
        let mut errors = ReadErrors::default();
        let files = walk::open_listed(|| self.list(), &self.opener, limits.output(), &mut errors);
        let bounds = walk::Bounds {
            payload: limits.output(),
            held: limits.output(),
        };
        let lasts = walk::lasts(&files, &mut errors);
        let boots = boot_order(self.release.boot_rule(), &files, &lasts);
        let paged = walk::page(&files, q.groups(), n, at, bounds, &boots, &mut errors);
        // The counts a filtered page read again after its lookups (journal
        // spec decision 13); the newest entry from the first header reads.
        let mut end = walk::end(&files, &lasts, &paged.counts, &boots);
        // The records shown past the end's newest entry: written during the
        // page, so a flush may copy them to a file the follow finds new.
        end.shown = paged
            .records
            .iter()
            .zip(&paged.files)
            .map(|(r, &file)| (r.cursor(), files[file].path.parent()))
            .filter(|(c, _)| {
                end.newest
                    .as_ref()
                    .is_none_or(|(n, _)| c.order(n, &boots).is_gt())
            })
            .map(|(c, dir)| Copied::of(&c, dir))
            .collect();
        Page {
            records: paged.records,
            more_older: paged.more_older,
            more_newer: paged.more_newer,
            oldest_chosen: paged.oldest_chosen,
            newest_chosen: paged.newest_chosen,
            end,
            errors,
        }
    }

    /// Every entry matching `q` at `at`, newest first, each read once:
    /// handed to `each` a step of at most `step` records at a time (with
    /// the step's read errors), until `each` breaks or the journal ends.
    /// The log viewer's whole-log search (journal spec,
    /// "Search"; tui spec, "Whole-log search, save and print").
    ///
    /// The records hold their `MESSAGE` fields alone. An object of another
    /// field is read once, within its step's output limit, then passed over
    /// in the entries after (at most 4,096 are remembered).
    ///
    /// `Tail` is every entry; `Before(c)` the entries before `c`,
    /// `AtOrBefore(c)` those and `c`, and `After(c)` the entries after it,
    /// each by the page's order (`Cursor::order`, decision 11), so a scan
    /// never cycles where paging forward can. The files are listed and
    /// opened once, and one backward walk goes on from step to step, so a
    /// scan of the whole journal reads about what one page of all of it
    /// does, where pages back read their distance from the tail each time.
    /// Like `Before`, every position reads its way from each file's tail
    /// (`After` skipping the older entries). Each step's records are read
    /// within `limits`' output limit: an entry that doesn't fit is
    /// reported in that step's errors and skipped, as a page leaves it
    /// out. No descriptor is held once it returns.
    pub fn scan(
        &self,
        q: &Query,
        at: &Position,
        step: usize,
        limits: &Limits,
        each: &mut dyn FnMut(Vec<Record>, ReadErrors) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let mut errors = ReadErrors::default();
        let mut files =
            walk::open_listed(|| self.list(), &self.opener, limits.output(), &mut errors);
        let bounds = walk::Bounds {
            payload: limits.output(),
            held: limits.output(),
        };
        let boots = match self.release.boot_rule() {
            BootRule::Realtime => BootOrder::none(),
            rule => {
                let lasts = walk::lasts(&files, &mut errors);
                boot_order(rule, &files, &lasts)
            }
        };
        // The walk reads most of each file: a sealed one's objects come
        // from blocks of 64 KiB, a pread each (`open::Blocks`). The tails
        // and the boot table above read a few objects a file, a pread each,
        // as a page does: a search that ends in the newest file reads no
        // block of the older ones.
        let blocks = Arc::default();
        for (id, file) in files.iter_mut().enumerate() {
            file.read_in_blocks(&blocks, id);
        }
        if !errors.is_empty() {
            each(Vec::new(), errors)?;
        }
        walk::scan_back(&files, q.groups(), at, step.max(1), bounds, &boots, each)
    }

    fn list(&self) -> walk::Listing {
        self.roots.list()
    }

    /// Follows the entries matching `q` from a page's end, `from`.
    ///
    /// What was written since the page comes as the first [`Batch`]
    /// (journal spec, "Starting a follow").
    ///
    /// The watches go on first, so nothing written once the files are
    /// open waits for a later event. Then the files are opened, and each
    /// is read from the entry count `from` recorded for it; a file the
    /// page didn't read (new since) is walked back from its newest entry
    /// to the newest one at or below `from`'s newest entry, by sd-journal's
    /// order within that entry's directory and by the flush-copy rule
    /// across directories. What that reads is merged as a drain merges
    /// it, so an entry written to /run after the page and flushed to /var
    /// before the follow shows once. Nothing written between the page and
    /// the follow is lost or shown twice, even after a page that matched
    /// nothing. A follow from `PageEnd::default()` reads every entry.
    ///
    /// The first batch holds at most `limits`' output limit per file, as a
    /// drain does; `Batch::more` says the limit stopped it, and the next
    /// [`Follower::drain`] goes on from there. Each drain then gives what
    /// was written since; [`Follower::wake_fd`] is what to wait on between
    /// drains.
    ///
    /// The follow keeps its files open, by inode, so a rotation's rename
    /// or a vacuum doesn't lose one, and orders entries of different boots
    /// as the page does (decision 11), its boot table read again from each
    /// file whose header changed.
    ///
    /// # Errors
    ///
    /// `OpenError::Inotify` or `OpenError::Watch` when the follow can't
    /// watch the journal's directories, and `OpenError::NothingToWatch`
    /// when none of them exists. Files that can't be opened are errors of
    /// the first batch.
    pub fn follow(
        &self,
        q: Query,
        from: &PageEnd,
        limits: &Limits,
    ) -> Result<(Follower, Batch), OpenError> {
        Follower::start(self, q, from, *limits)
    }
}

impl Roots {
    /// The source these roots were opened from (the local journal's
    /// directories stand for `Source::Local`).
    fn source(&self) -> Source {
        match self {
            Roots::Local(_) => Source::Local,
            Roots::Directory(path) => Source::Directory(path.clone()),
            Roots::Files(paths) => Source::Files(paths.clone()),
        }
    }

    /// The journal files now, in sd-journal's search order.
    fn list(&self) -> walk::Listing {
        let mut out = walk::Listing::default();
        match self {
            Roots::Local(dirs) => {
                for d in dirs {
                    walk::journal_files_in(d, true, &mut out);
                }
            }
            Roots::Directory(d) => walk::directory_files(d, &mut out),
            Roots::Files(paths) => out.paths.clone_from(paths),
        }
        out
    }
}

/// The order between boots `rule` gives for `files`, each with its newest
/// readable entry in `lasts` (`walk::lasts`): none on 22.04; on 24.04 and
/// 26.04 the table of the files' tails (`JournalFile::tail`), on 26.04
/// with each boot's newest file's tail-entry machine id when two boots or
/// more are in it.
fn boot_order(rule: BootRule, files: &[JournalFile], lasts: &[Option<(u64, Entry)>]) -> BootOrder {
    let table = || {
        BootOrder::of(
            files
                .iter()
                .zip(lasts)
                .map(|(f, last)| f.tail(last.as_ref())),
        )
    };
    match rule {
        BootRule::Realtime => BootOrder::none(),
        BootRule::NewestTail => table(),
        BootRule::NewestTailEntryMachine => {
            let mut boots = table();
            boots.name_machines(|i| files[i].tail_machine_id(lasts[i].as_ref()));
            boots
        }
    }
}

/// The local journal's directories: each of `host`'s roots joined with the
/// machine id read from its machine-id file, in lower case as journald
/// names the directories. The file holds the id and at most one newline,
/// as systemd reads it (`MachineId`); anything else is refused, and the
/// path is built from the parsed id, not the file's text (security audit
/// L1).
fn local_dirs(host: &open::Host) -> Result<[PathBuf; 2], OpenError> {
    let path = &host.machine_id;
    let bytes = open::read_machine_id(path).map_err(|source| OpenError::MachineId {
        path: path.clone(),
        source,
    })?;
    let text = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let id = std::str::from_utf8(text)
        .ok()
        .and_then(|t| MachineId::parse(t).ok())
        .ok_or_else(|| OpenError::InvalidMachineId {
            path: Some(path.clone()),
        })?;
    let id = id.to_string();
    Ok(host.roots.clone().map(|r| r.join(&id)))
}

/// A position in the merged stream, and what a cursor names: sd-journal's
/// cursor text, `s=SEQNUM_ID;i=SEQNUM;b=BOOT_ID;m=MONOTONIC;t=REALTIME;x=XOR_HASH`
/// (`sd_journal_get_cursor`, src/libsystemd/sd-journal/sd-journal.c): the
/// ids as 32 lowercase hex digits, the numbers in hex. journalctl prints the
/// same text as `__CURSOR`. `Display` writes it and `FromStr` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cursor {
    seqnum_id: [u8; 16],
    seqnum: u64,
    boot_id: [u8; 16],
    monotonic: u64,
    realtime: u64,
    xor_hash: u64,
}

impl Cursor {
    /// sd-journal's order between two entries, the same between two heads
    /// (`compare_locations`) and between a head and a location
    /// (`compare_with_location`): the same sequence-number space orders by
    /// seqnum; the same boot by monotonic time; different boots by `boots`;
    /// otherwise realtime; the XOR hash breaks ties.
    ///
    /// `boots` is the release's (decision 11): systemd 249 has no boot step
    /// (journal-file.c v249, `journal_file_compare_locations`),
    /// `BootOrder::none`; 255 and 259 put `compare_boot_ids` between the
    /// monotonic and the realtime step (sd-journal.c v255 and v259
    /// `compare_locations` and `compare_with_location`), which orders boots
    /// of one machine by their newest file's tail realtime and leaves
    /// others equal (`BootOrder`). The order isn't transitive across
    /// seqnum ids and boots, and the boot step adds cycles of its own: a
    /// boot missing from the table compares equal to every other, so
    /// realtime orders its pairs while the table orders the rest. It is
    /// never handed to a sort: the merges keep journalctl's arg-min and
    /// arg-max in file order (`real_journal_next`), so the result is
    /// decided by the files' order and the comparisons alone, as
    /// journalctl's is.
    fn order(&self, other: &Self, boots: &BootOrder) -> std::cmp::Ordering {
        if self.seqnum_id == other.seqnum_id {
            let o = self.seqnum.cmp(&other.seqnum);
            if o.is_ne() {
                return o;
            }
        }
        let o = if self.boot_id == other.boot_id {
            self.monotonic.cmp(&other.monotonic)
        } else {
            boots.compare(&self.boot_id, &other.boot_id)
        };
        if o.is_ne() {
            return o;
        }
        self.realtime
            .cmp(&other.realtime)
            .then(self.xor_hash.cmp(&other.xor_hash))
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "s={};i={:x};b={};m={:x};t={:x};x={:x}",
            file::HexId(&self.seqnum_id),
            self.seqnum,
            file::HexId(&self.boot_id),
            self.monotonic,
            self.realtime,
            self.xor_hash
        )
    }
}

impl std::str::FromStr for Cursor {
    type Err = QueryError;

    /// Each of the six keys once, in any order; other keys are ignored
    /// (sd-journal refuses a key longer than one letter; sb parses only
    /// cursors it or journalctl printed).
    fn from_str(text: &str) -> Result<Self, QueryError> {
        let mut c = Self {
            seqnum_id: [0; 16],
            seqnum: 0,
            boot_id: [0; 16],
            monotonic: 0,
            realtime: 0,
            xor_hash: 0,
        };
        // One bit per key: a repeated key can't stand in for a missing one.
        let mut seen = 0u8;
        for part in text.split(';') {
            let (k, v) = part.split_once('=').ok_or(QueryError::BadCursor)?;
            let bit = match k {
                "s" => {
                    c.seqnum_id = parse_id(v)?;
                    1
                }
                "i" => {
                    c.seqnum = parse_hex(v)?;
                    2
                }
                "b" => {
                    c.boot_id = parse_id(v)?;
                    4
                }
                "m" => {
                    c.monotonic = parse_hex(v)?;
                    8
                }
                "t" => {
                    c.realtime = parse_hex(v)?;
                    16
                }
                "x" => {
                    c.xor_hash = parse_hex(v)?;
                    32
                }
                _ => continue,
            };
            seen |= bit;
        }
        if seen == 63 {
            Ok(c)
        } else {
            Err(QueryError::BadCursor)
        }
    }
}

/// A 128-bit id: exactly 32 hex digits
/// (<https://docs.rs/hex/0.4.3/hex/fn.decode_to_slice.html>).
fn parse_id(v: &str) -> Result<[u8; 16], QueryError> {
    let mut out = [0u8; 16];
    hex::decode_to_slice(v, &mut out).map_err(|_| QueryError::BadCursor)?;
    Ok(out)
}

/// A cursor number: hex digits only. Deliberately stricter than systemd
/// 249's `sscanf("%llx")`, which also takes `+3`, `0x3` and trailing junk:
/// sb only parses cursors it or journalctl printed.
fn parse_hex(v: &str) -> Result<u64, QueryError> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(QueryError::BadCursor);
    }
    u64::from_str_radix(v, 16).map_err(|_| QueryError::BadCursor)
}

/// A boot's id, from the entry header (journalctl prints it as
/// `_BOOT_ID`). `Display` writes 32 lowercase hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BootId([u8; 16]);

impl BootId {
    /// The id's 16 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for BootId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", file::HexId(&self.0))
    }
}

/// A syslog priority: journald's `PRIORITY` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Priority {
    /// 0, `LOG_EMERG`.
    Emergency,
    /// 1, `LOG_ALERT`.
    Alert,
    /// 2, `LOG_CRIT`.
    Critical,
    /// 3, `LOG_ERR`.
    Error,
    /// 4, `LOG_WARNING`.
    Warning,
    /// 5, `LOG_NOTICE`.
    Notice,
    /// 6, `LOG_INFO`.
    Info,
    /// 7, `LOG_DEBUG`.
    Debug,
}

impl Priority {
    /// A `PRIORITY` value as journalctl reads it: one digit, 0 to 7
    /// (`output_short`, src/shared/logs-show.c v255).
    fn parse(value: &[u8]) -> Option<Self> {
        Some(match value {
            b"0" => Self::Emergency,
            b"1" => Self::Alert,
            b"2" => Self::Critical,
            b"3" => Self::Error,
            b"4" => Self::Warning,
            b"5" => Self::Notice,
            b"6" => Self::Info,
            b"7" => Self::Debug,
            _ => return None,
        })
    }
}

/// One entry read for output: where it is, and its fields in item order,
/// raw (journal spec, assumption 5). Turning them into terminal text is
/// sb-term-ui's `DisplayText`.
#[derive(Debug, Clone)]
pub struct Record {
    cursor: Cursor,
    fields: Vec<Field>,
}

/// One `FIELD=value` DATA payload. The records of a page that carry the
/// same DATA object share its bytes: most fields of a unit's entries
/// repeat.
#[derive(Debug, Clone)]
struct Field {
    payload: Arc<[u8]>,
    /// Where the first `=` is.
    eq: usize,
}

impl Field {
    /// A payload split at its first `=`; `None` for a payload without one,
    /// which isn't a field.
    fn new(payload: Vec<u8>) -> Option<Self> {
        let eq = payload.iter().position(|&b| b == b'=')?;
        Some(Self {
            payload: payload.into(),
            eq,
        })
    }

    fn name(&self) -> &[u8] {
        &self.payload[..self.eq]
    }

    fn value(&self) -> &[u8] {
        &self.payload[self.eq + 1..]
    }
}

impl Record {
    /// Where the entry is: `Position::Before` or `Position::After` from it
    /// is a page next to this entry. The page next to a whole page starts
    /// from `Page::oldest_chosen` or `Page::newest_chosen` instead: those
    /// step past the entries the page chose but couldn't show.
    #[must_use]
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// The entry's wall-clock time (`__REALTIME_TIMESTAMP`); `None` when
    /// it is out of jiff's range, as a corrupt or foreign file's can be.
    #[must_use]
    pub fn realtime(&self) -> Option<jiff::Timestamp> {
        let micros = i64::try_from(self.cursor.realtime).ok()?;
        jiff::Timestamp::from_microsecond(micros).ok()
    }

    /// The boot the entry was written in.
    #[must_use]
    pub fn boot_id(&self) -> BootId {
        BootId(self.cursor.boot_id)
    }

    /// The first `MESSAGE` value.
    #[must_use]
    pub fn message(&self) -> Option<&[u8]> {
        self.value_of(b"MESSAGE")
    }

    /// The first value of the field `name`.
    #[must_use]
    pub fn field(&self, name: &FieldName) -> Option<&[u8]> {
        self.value_of(name.as_bytes())
    }

    /// Every field, as raw name and value bytes in item order, a repeated
    /// field once per value. Names aren't checked against journald's rule
    /// (Difference 14): a corrupt or foreign file's are handed out as they
    /// are, for the viewer to sanitize.
    pub fn fields(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.fields.iter().map(|f| (f.name(), f.value()))
    }

    /// The `PRIORITY` field as journalctl reads it; `None` without one, or
    /// for a value other than one digit from 0 to 7.
    #[must_use]
    pub fn priority(&self) -> Option<Priority> {
        self.value_of(b"PRIORITY").and_then(Priority::parse)
    }

    fn value_of(&self, name: &[u8]) -> Option<&[u8]> {
        self.fields
            .iter()
            .find(|f| f.name() == name)
            .map(Field::value)
    }
}

/// What a follow read: the matching entries written since the last drain
/// (or, for `Journal::follow`'s first batch, since the page), oldest
/// first, and what went wrong. Built by `Journal::follow` and
/// `Follower::drain` only: more fields can come.
#[derive(Debug)]
#[non_exhaustive]
pub struct Batch {
    /// The new entries, oldest first.
    pub records: Vec<Record>,
    /// The output limit stopped a file in this batch: the entries from
    /// there come with the next drain, none lost. Drain again before
    /// waiting on the wake descriptor, which may show nothing new.
    pub more: bool,
    /// A read was left to be made again at the next drain (an entry,
    /// slot, list or header journald may still have been writing): drain
    /// again in a while even without a wake, as journald's next write may
    /// be a long time coming. Without it, a drain with no wake reads
    /// nothing new.
    pub waiting: bool,
    /// What couldn't be read.
    pub errors: ReadErrors,
}

// What a caller moves into `spawn_blocking` or shares across threads
// (journal spec, assumption 3).
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    const fn send_static<T: Send + 'static>() {}
    send_sync::<Journal>();
    send_static::<Page>();
    send_static::<Batch>();
    send_static::<Follower>();
    // `Follower::wake_fd`'s descriptor, for the caller's readiness wait.
    send_static::<std::os::fd::OwnedFd>();
    send_static::<PageEnd>();
    send_static::<MachineId>();
    send_static::<Record>();
    send_static::<Query>();
    send_static::<Position>();
    send_static::<Limits>();
};

#[cfg(test)]
mod tests;
