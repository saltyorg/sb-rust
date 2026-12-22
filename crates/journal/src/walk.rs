//! A page's walk across a journal's files: the files found and opened,
//! each file's matches walked newest first, the newest N across them
//! (`newest`, as journalctl's `-n` finds them), then only those read for
//! output (`decode`) within the output limit.
//!
//! A page opens its files itself and drops them when it returns, so a
//! file cut short between pages is read afresh by the next. An `Io` error
//! from a cut made while a page reads is that page's error, reported; the
//! next page reads the new header (the follow, which keeps files open,
//! decides its own handling).

use crate::boots::BootOrder;
use crate::file::{
    ChainCache, DataRef, DecompressScratch, EntriesRev, Entry, EntryList, JournalFile, Key, Met,
    Probe,
};
use crate::open::Opener;
use crate::rules::Group;
use crate::{
    Cursor, Field, FileEnd, PageEnd, Position, ReadError, ReadErrorKind, ReadErrors, Record,
};
use foldhash::fast::RandomState;
use itertools::{Either, Itertools};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, hash_map};
use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

type Result<T, E = ReadError> = std::result::Result<T, E>;

/// Where `e`, an entry of `f`, is.
pub(crate) fn location(f: &JournalFile, e: &Entry) -> Cursor {
    Cursor {
        seqnum_id: f.header.seqnum_id,
        seqnum: e.seqnum,
        boot_id: e.boot_id,
        monotonic: e.monotonic,
        realtime: e.realtime,
        xor_hash: e.xor_hash,
    }
}

/// The journal files a listing found, and what it couldn't read.
#[derive(Debug, Default)]
pub(crate) struct Listing {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) errors: Vec<ReadError>,
}

/// The `*.journal` and `*.journal~` files directly in `dir`, sorted. A
/// directory that doesn't exist adds nothing when `missing_ok` (a local
/// journal root may not exist); any other failure is reported, never a
/// file dropped silently.
pub(crate) fn journal_files_in(dir: &Path, missing_ok: bool, out: &mut Listing) {
    let mut found = Vec::new();
    scan(dir, missing_ok, out, &mut found, &mut Vec::new());
    out.paths.extend(found);
}

/// `*.journal` and `*.journal~` files in `dir` and its machine-id
/// subdirectories (names of 32 bytes), as `journalctl -D` reads them: the
/// directory's own first, then each subdirectory's, by name.
pub(crate) fn directory_files(dir: &Path, out: &mut Listing) {
    let (mut found, mut subdirs) = (Vec::new(), Vec::new());
    scan(dir, false, out, &mut found, &mut subdirs);
    out.paths.extend(found);
    subdirs.sort();
    for sub in subdirs {
        journal_files_in(&sub, true, out);
    }
}

/// A journal file's name, as bytes: `*.journal` or `*.journal~`.
pub(crate) fn is_journal_name(name: &[u8]) -> bool {
    name.ends_with(b".journal") || name.ends_with(b".journal~")
}

/// One `read_dir` of `dir`: its journal files into `files`, sorted, and
/// its machine-id subdirectories into `subdirs`. Why not walkdir (in the
/// tree): its depth-first, name-ordered walk puts a subdirectory's files
/// among the directory's own, where `journalctl -D` reads the directory's
/// own first, and it has no rule for a local root that doesn't exist.
/// A journal file's name is taken when it is a regular file or a symlink
/// (to anything, dangling too), as sd-journal's `dirent_is_journal_file`
/// takes `DT_REG` and `DT_LNK`; the open then refuses a symlink (journal
/// spec, Difference 4), so it is reported, never dropped silently. Its
/// type is the directory entry's own (`DirEntry::file_type`, which doesn't
/// follow symlinks:
/// <https://doc.rust-lang.org/std/fs/struct.DirEntry.html#method.file_type>);
/// a name whose type can't be read is listed too, for its open to report.
/// Other types (a FIFO, a socket, a device, a directory) aren't journal
/// files, as for sd-journal. Subdirectories are found through symlinks, as
/// sd-journal follows them: a 32-byte name that can't be stat'ed isn't
/// taken as one; it is only a candidate, never a journal file.
fn scan(
    dir: &Path,
    missing_ok: bool,
    out: &mut Listing,
    files: &mut Vec<PathBuf>,
    subdirs: &mut Vec<PathBuf>,
) {
    let failed = |source: std::io::Error| ReadError {
        path: Some(dir.to_path_buf()),
        kind: ReadErrorKind::Io {
            context: "list the directory".to_owned(),
            source,
        },
    };
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if missing_ok && e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            out.errors.push(failed(e));
            return;
        }
    };
    for entry in rd {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                out.errors.push(failed(e));
                continue;
            }
        };
        let p = entry.path();
        // Names as bytes, as sd-journal compares them: a name that isn't
        // UTF-8 is still a journal file's.
        let name = p.file_name().map_or_default(OsStr::as_encoded_bytes);
        let journal = is_journal_name(name);
        if !journal && name.len() != 32 {
            continue;
        }
        if journal {
            let kind = entry.file_type();
            if kind
                .as_ref()
                .map_or(true, |t| t.is_file() || t.is_symlink())
            {
                files.push(p);
            }
        } else if std::fs::metadata(&p).is_ok_and(|m| m.is_dir()) {
            subdirs.push(p);
        }
    }
    files.sort();
}

/// Open each file through `opener`. A file that can't be opened is
/// returned as its error, never dropped silently (an unsupported format
/// names the file).
fn open(paths: &[PathBuf], opener: &Opener, output: usize) -> (Vec<JournalFile>, Vec<ReadError>) {
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for p in paths {
        match JournalFile::open_with(p, opener) {
            Ok(f) => {
                f.bound_entries(output);
                files.push(f);
            }
            Err(e) => errors.push(e),
        }
    }
    (files, errors)
}

/// How many times a listing that changed is opened again (a page,
/// `open_listed`) or matched again (a follow's rescan), before
/// `ListChanging` is reported.
pub(crate) const RELISTS: usize = 3;

/// Open the files `list` names, then list again. A rotation between
/// listing and opening renames the active file away and a new file takes
/// its name, so the archived file's entries would be missing without an
/// error; when the list changed, open again, up to `RELISTS` times.
/// (journalctl lists once and has the same race: Difference 11.) A
/// rotation after the
/// second listing is harmless: an open file is read through its descriptor
/// under its new name. The errors listing and opening are one per file at
/// most, so they are shown outside the read errors' cap. Each file is
/// bounded by the `output` limit before anything else reads it
/// (`JournalFile::bound_entries`): a follow's start reads tails and walks
/// back before its first poll.
pub(crate) fn open_listed(
    mut list: impl FnMut() -> Listing,
    opener: &Opener,
    output: usize,
    errors: &mut ReadErrors,
) -> Vec<JournalFile> {
    let mut listing = list();
    for _ in 0..RELISTS {
        let (files, failed) = open(&listing.paths, opener, output);
        let again = list();
        if again.paths == listing.paths {
            again
                .errors
                .into_iter()
                .chain(failed)
                .for_each(|e| errors.add_open(e));
            return files;
        }
        listing = again;
    }
    let (files, failed) = open(&listing.paths, opener, output);
    listing
        .errors
        .into_iter()
        .chain(failed)
        .for_each(|e| errors.add_open(e));
    errors.add(ReadError::of_page(ReadErrorKind::ListChanging));
    files
}

/// A page's bounds, in bytes: the payload it reads and decodes, and the
/// candidates it holds before decoding.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    pub(crate) payload: usize,
    pub(crate) held: usize,
}

/// A page's records, the chosen entries it reached, and whether matching
/// entries lie beyond those.
#[derive(Debug)]
pub(crate) struct Paged {
    pub(crate) records: Vec<Record>,
    pub(crate) more_older: bool,
    pub(crate) more_newer: bool,
    /// Per file, the entry count the page hands over (`end`): the second
    /// header read's for a filtered page (`reread`), else the header's.
    pub(crate) counts: Vec<u64>,
    /// Each record's file, as an index into the page's files.
    pub(crate) files: Vec<usize>,
    /// The oldest and newest chosen entries the page read, shown or not
    /// (`Page::oldest_chosen`).
    pub(crate) oldest_chosen: Option<Cursor>,
    pub(crate) newest_chosen: Option<Cursor>,
}

/// The `n` matching entries at `at`, oldest first. `groups` empty means
/// every entry.
///
/// - `Tail` and `Before(c)`: the newest `n`, before `c` for `Before`
///   (`newest`). `more_older` is whether the merge had one more to give;
///   `more_newer`, for `Before`, whether the walk passed a matching entry
///   at or after `c` (it reads all of them on its way back).
/// - `After(c)`: journalctl 259's `--after-cursor`, its seek's bisects
///   emulated, then forward (forward.rs, journal spec decision 10).
///   `more_newer` is whether more than `n` lay after the landing;
///   `more_older`, whether a matching entry lies before where the page
///   started.
///
/// Either flag is also set when the output limit left a chosen entry out
/// on that side of the entries reached (`Reached`); an entry reached but
/// not shown (unreadable, or alone over the limit) doesn't set it. Every
/// comparison, the merges' and `Before`'s against its cursor, orders boots
/// by `boots` (`Cursor::order`).
pub(crate) fn page(
    files: &[JournalFile],
    groups: &[Group],
    n: usize,
    at: &Position,
    bounds: Bounds,
    boots: &BootOrder,
    errors: &mut ReadErrors,
) -> Paged {
    let held = bounds.held / std::mem::size_of::<Candidate>();
    let beyond = Cell::new(false);
    let (picked, more_older, more_newer, from, counts) = match at {
        Position::Tail => {
            let (walks, counts) = walks(files, groups, |_: &Cursor| Step::Take, None, errors);
            let (picked, more) =
                newest(&mut Merge::new(walks, boots), n, held, bounds.held, errors);
            (picked, more, false, End::Newest, counts)
        }
        Position::Before(c) => {
            let step = |l: &Cursor| {
                if l.order(c, boots).is_lt() {
                    Step::Take
                } else {
                    beyond.set(true);
                    Step::Skip
                }
            };
            let (walks, counts) = walks(files, groups, step, Some(c), errors);
            let (picked, more) =
                newest(&mut Merge::new(walks, boots), n, held, bounds.held, errors);
            (picked, more, beyond.get(), End::Newest, counts)
        }
        Position::AtOrBefore(c) => {
            let step = |l: &Cursor| {
                if l.order(c, boots).is_gt() {
                    beyond.set(true);
                    Step::Skip
                } else {
                    Step::Take
                }
            };
            let (walks, counts) = walks(files, groups, step, Some(c), errors);
            let (picked, more) =
                newest(&mut Merge::new(walks, boots), n, held, bounds.held, errors);
            (picked, more, beyond.get(), End::Newest, counts)
        }
        Position::Head => {
            let fwd = crate::forward::head(files, groups, n, bounds.held, boots, errors);
            let (picked, older, newer) = (fwd.picked, fwd.more_older, fwd.more_newer);
            (picked, older, newer, End::Oldest, fwd.counts)
        }
        Position::After(c) => {
            let fwd = crate::forward::after(files, groups, n, c, bounds.held, boots, errors);
            let (picked, older, newer) = (fwd.picked, fwd.more_older, fwd.more_newer);
            (picked, older, newer, End::Oldest, fwd.counts)
        }
    };
    let mut kept = Kept::default();
    let (records, record_files, reached) =
        decode(files, &picked, from, bounds.payload, &mut kept, errors);
    Paged {
        records,
        more_older: more_older || reached.older,
        more_newer: more_newer || reached.newer,
        counts,
        files: record_files,
        oldest_chosen: reached.oldest,
        newest_chosen: reached.newest,
    }
}

/// `Journal::scan`: the entries at `at`, newest first, in steps of at
/// most `step`, from one backward walk per file (`walks`) and one merge
/// that goes on from step to step (`newest` stops before the head it
/// would take next, which the merge keeps), each step decoded within the
/// output limit (`decode`, from the newest end) and handed to `each` with
/// the errors met since the last step. A step that found nothing is
/// handed on only when it has errors.
pub(crate) fn scan_back(
    files: &[JournalFile],
    groups: &[Group],
    at: &Position,
    step: usize,
    bounds: Bounds,
    boots: &BootOrder,
    each: &mut dyn FnMut(Vec<Record>, ReadErrors) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut errors = ReadErrors::default();
    let held = bounds.held / std::mem::size_of::<Candidate>();
    let keep = |l: &Cursor| {
        let take = match at {
            Position::Tail | Position::Head => true,
            Position::Before(c) => l.order(c, boots).is_lt(),
            Position::AtOrBefore(c) => !l.order(c, boots).is_gt(),
            Position::After(c) => l.order(c, boots).is_gt(),
        };
        if take { Step::Take } else { Step::Skip }
    };
    let seek = match at {
        Position::Before(c) | Position::AtOrBefore(c) => Some(c),
        _ => None,
    };
    let (walks, _counts) = walks(files, groups, keep, seek, &mut errors);
    let mut merge = Merge::new(walks, boots);
    // Keep one decompression scratch (`FrameDecoder` + 64 KiB chunk buffer)
    // across steps while keeping `Payloads` scoped per `decode` call, so
    // memory is bound as a page's is. The known objects of other fields go
    // on across the steps too, so those count against a step's limit only
    // where they are read (journal spec, "Messages only").
    let mut kept = Kept {
        scratch: DecompressScratch::default(),
        others: Some(Others::default()),
    };
    loop {
        let (picked, more) = newest(&mut merge, step, held, bounds.held, &mut errors);
        let mut records = decode_all(files, &picked, bounds.payload, &mut kept, &mut errors);
        records.reverse();
        if !records.is_empty() || !errors.is_empty() {
            each(records, std::mem::take(&mut errors))?;
        }
        if !more {
            return ControlFlow::Continue(());
        }
    }
}

/// `picked` (oldest first) decoded from the newest end, every one of
/// them: where the output limit stops `decode`, the entries it left out
/// are decoded next within a limit of their own, so a scan's step hands
/// on its whole step (a page leaves them for the next page; a scan's
/// merge has passed them). The limit's own error goes with them, as
/// nothing is left out; the others are kept. Oldest first.
fn decode_all(
    files: &[JournalFile],
    picked: &[Candidate],
    payload_limit: usize,
    kept: &mut Kept,
    errors: &mut ReadErrors,
) -> Vec<Record> {
    let mut parts = Vec::new();
    let mut rest = picked;
    while !rest.is_empty() {
        let mut found = ReadErrors::default();
        let (part, _files, reached) =
            decode(files, rest, End::Newest, payload_limit, kept, &mut found);
        let left_out = reached
            .oldest
            .filter(|_| reached.older)
            .and_then(|oldest| rest.iter().position(|c| c.location == oldest));
        if left_out.is_some() {
            found
                .shown
                .retain(|e| !matches!(e.kind(), ReadErrorKind::OutputLimit { .. }));
        }
        errors.absorb(found);
        parts.push(part);
        match left_out {
            Some(oldest) => rest = &rest[..oldest],
            None => break,
        }
    }
    parts.into_iter().rev().flatten().collect()
}

/// Each file's newest readable entry in its main list, with its offset,
/// read once per page for its end and for the boot table
/// (`JournalFile::tail`). An archived file's is where its header says
/// (`JournalFile::archived_tail`); any other's, and one the header doesn't
/// give, is walked to. As systemd 255's and 259's `generic_array_get`
/// going up (journal-file.c, which `journal_file_next_entry(f, 0,
/// DIRECTION_UP)` calls; 249's returns the error instead), an entry or
/// array that can't be read is passed over for the next older one; here
/// each is reported too. `None` for a file with no readable entry. On a
/// file none of whose entries can be read, that is a read of each.
pub(crate) fn lasts(files: &[JournalFile], errors: &mut ReadErrors) -> Vec<Option<(u64, Entry)>> {
    files
        .iter()
        .map(|f| {
            if let Some(last) = f.archived_tail() {
                return Some(last);
            }
            for r in f.all_entries_rev() {
                match r.and_then(|off| Ok((off, f.entry(off)?))) {
                    Ok(l) => return Some(l),
                    Err(err) => errors.add(err),
                }
            }
            None
        })
        .collect()
}

/// Where the page ends (`PageEnd`): each opened file's inode and the
/// entry count the page hands over (`counts`, `Paged::counts`), and the
/// newest entry across them (`lasts`, one per file, from the first header
/// reads), unfiltered, by sd-journal's order with the page's `boots` (the
/// earlier file on a tie, as `newest` keeps it; spelled out for the reason
/// `Merge::best` gives), with its file's directory. A file with no newest
/// entry still has its count.
pub(crate) fn end(
    files: &[JournalFile],
    lasts: &[Option<(u64, Entry)>],
    counts: &[u64],
    boots: &BootOrder,
) -> PageEnd {
    let mut newest: Option<(Cursor, &JournalFile)> = None;
    for (f, last) in files.iter().zip(lasts) {
        let Some((_, e)) = last else { continue };
        let l = location(f, e);
        if newest
            .as_ref()
            .is_none_or(|(b, _)| l.order(b, boots).is_gt())
        {
            newest = Some((l, f));
        }
    }
    PageEnd {
        files: files
            .iter()
            .zip(counts)
            .map(|(f, &n_entries)| FileEnd {
                inode: f.inode,
                file_id: f.header.file_id,
                n_entries,
            })
            .collect(),
        newest: newest.map(|(l, f)| (l, f.path.parent().map(Path::to_path_buf))),
        shown: Vec::new(),
    }
}

/// One lazy walk per file, newest first, and each file's count to hand
/// over (`file_walk`). A group whose terms can't be looked up is reported
/// in `errors` and left out, the other groups still match, as sd-journal
/// leaves out what it can't iterate and keeps the rest: `.journal~` files
/// are exactly the ones left dirty.
fn walks<'a, S>(
    files: &'a [JournalFile],
    groups: &'a [Group],
    step: S,
    seek: Option<&Cursor>,
    errors: &mut ReadErrors,
) -> (Vec<impl Iterator<Item = Result<Candidate>> + 'a>, Vec<u64>)
where
    S: Fn(&Cursor) -> Step + Copy + 'a,
{
    let (mut out, mut counts) = (Vec::new(), Vec::new());
    for (file, f) in files.iter().enumerate() {
        // Only a file of the cursor's seqnum id: there the page's order
        // is the sequence numbers' (`Cursor::order`), and its lists' items
        // rise with them.
        let below = seek
            .filter(|c| c.seqnum_id == f.header.seqnum_id)
            .map(|c| c.seqnum);
        let (walk, count) = file_walk(f, groups, step, below, errors);
        counts.push(count);
        out.push(walk.map(move |r| {
            r.map(|(offset, (location, items))| Candidate {
                location,
                file,
                offset,
                items,
            })
        }));
    }
    (out, counts)
}

/// Read the chosen entries for output, from the end the page pages from
/// (`from`: newest first for `Tail` and `Before`, oldest first for
/// `After`), within one output limit for the page (`payload_limit`), which
/// every read spends, failed ones too. Entries share most DATA objects (a
/// unit's _PID, _COMM, _HOSTNAME and so on): each is read and decompressed
/// once, and one that failed isn't decoded again for the next entry
/// listing it. An entry that can't be read is reported and skipped, as
/// sd-journal skips an entry it can't read (`output_json` on -EBADMSG). The
/// first entry that doesn't fit ends the output, so it has no gap: a page
/// back from the oldest chosen entry reached (a page forward from the
/// newest, `Reached`) goes on from there. The entries left out, at the far end, are reported. An entry
/// that doesn't fit the whole limit, read before anything else, is reported
/// and skipped instead (Difference 5): stopping there would show nothing at
/// all.
///
/// Also returns each record's file (an index into `files`), and the
/// chosen entries the page reached (`Reached`).
fn decode(
    files: &[JournalFile],
    picked: &[Candidate],
    from: End,
    payload_limit: usize,
    kept: &mut Kept,
    errors: &mut ReadErrors,
) -> (Vec<Record>, Vec<usize>, Reached) {
    let mut out = Vec::with_capacity(picked.len());
    // Each record's file, as an index into `files`.
    let mut from_files = Vec::with_capacity(picked.len());
    // The oldest and newest chosen entries reached (shown, or skipped as
    // unreadable or too large), as indexes into `picked`.
    let mut reached: Option<(usize, usize)> = None;
    // Indexes into `picked` (oldest first), in reading order.
    // <https://docs.rs/itertools/0.16.0/itertools/enum.Either.html>: an
    // iterator of either range, unboxed.
    let order = match from {
        End::Newest => Either::Left((0..picked.len()).rev()),
        End::Oldest => Either::Right(0..picked.len()),
    };
    let mut payloads = Payloads::with_kept(std::mem::take(kept));
    let mut left = payload_limit;
    for (i, at) in order.enumerate() {
        let c = &picked[at];
        let f = &files[c.file];
        let whole = left == payload_limit;
        let read = match &c.items {
            Some(items) => record_items(f, c.location, items, &mut payloads, c.file, &mut left),
            None => f
                .entry(c.offset)
                .and_then(|e| record(f, &e, &mut payloads, c.file, &mut left)),
        };
        // Each arm but the limit's (which leaves this entry and the rest
        // out) reaches the entry: shown, or skipped and reported.
        if !matches!(&read, Err(err) if err.is_over_limit() && !whole) {
            reached = Some(reached.map_or((at, at), |(lo, hi)| (lo.min(at), hi.max(at))));
        }
        match read {
            Ok(r) => {
                out.push(r);
                from_files.push(c.file);
            }
            Err(err) if err.is_over_limit() && whole => {
                errors.add(ReadError {
                    kind: ReadErrorKind::TooLarge {
                        context: err.kind.to_string(),
                        limit: payload_limit,
                    },
                    path: err.path,
                });
                // Nothing was read before it, so all the cache holds is
                // its own fields: drop them with it.
                payloads.fields.clear();
                left = payload_limit;
            }
            Err(err) if err.is_over_limit() => {
                let (limit, left_out) = (payload_limit, picked.len() - i);
                let kind = match from {
                    End::Newest => ReadErrorKind::OutputLimit { limit, left_out },
                    End::Oldest => ReadErrorKind::OutputLimitNewer { limit, left_out },
                };
                errors.add(ReadError::of_page(kind));
                break;
            }
            Err(err) => errors.add(err),
        }
    }
    *kept = payloads.kept;
    if from == End::Newest {
        out.reverse();
        from_files.reverse();
    }
    // The first entry read has the whole limit, so it is reached whenever
    // one is chosen: `None` only for a page that chose nothing.
    let reached = reached.map_or_else(Reached::default, |(oldest, newest)| Reached {
        older: oldest > 0,
        newer: newest + 1 < picked.len(),
        oldest: Some(picked[oldest].location),
        newest: Some(picked[newest].location),
    });
    (out, from_files, reached)
}

/// The end of its chosen entries a page reads first: the one it pages
/// from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Newest,
    Oldest,
}

/// The chosen entries a page reached: those it read, shown or skipped as
/// unreadable or too large (reported), not those the output limit left
/// out. Its oldest and newest, and whether chosen entries the limit left
/// out lie older or newer than them. A page from those cursors steps past
/// an entry that can't be shown, and meets the left-out ones again
/// (page-M1, page-M2). All empty for a page that chose nothing.
#[derive(Debug, Clone, Copy, Default)]
struct Reached {
    older: bool,
    newer: bool,
    oldest: Option<Cursor>,
    newest: Option<Cursor>,
}

/// An entry a file's walk chose: its location for the merge, where to
/// read it once it is among the entries shown, and (while within the page's
/// held-byte budget) the DATA item offsets already parsed during the walk
/// so `decode` does not re-read the entry object.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub(crate) location: Cursor,
    pub(crate) file: usize,
    pub(crate) offset: u64,
    pub(crate) items: Option<Box<[u64]>>,
}

/// Charge `c`'s struct size against `used_bytes`, and keep `c.items` only
/// while both struct and item heap bytes together stay within `held_bytes`;
/// drop `c.items` otherwise so `decode` re-reads the entry on demand without
/// exceeding `bounds.held`.
pub(crate) fn cap_candidate_items(c: &mut Candidate, used_bytes: &mut usize, held_bytes: usize) {
    *used_bytes = used_bytes.saturating_add(std::mem::size_of::<Candidate>());
    if let Some(items) = &c.items {
        let cost = items.len().saturating_mul(std::mem::size_of::<u64>());
        if used_bytes.saturating_add(cost) <= held_bytes {
            *used_bytes += cost;
        } else {
            c.items = None;
        }
    }
}

/// The files' walks (each newest first) merged into one stream, newest
/// first. This is how `journalctl -n` finds the newest: `sd_journal_seek_tail`,
/// then `sd_journal_previous_skip`, which is `real_journal_next` going up
/// (v249 sd-journal.c). Every file first moves past heads that aren't
/// strictly before the last entry taken, then the largest head by
/// `journal_file_compare_locations` is taken, the earlier file on a tie.
/// So a flushed copy is shown once, from the earlier file in search order,
/// and only the heads are read: a file's walk goes no further back than
/// the entries it contributes, plus one head. journalctl then walks forward
/// again from the oldest entry taken; that second walk isn't modelled
/// (Difference 15).
///
/// An error a walk yields is reported and the walk goes on: the walks
/// pass over what they can't read (an entry, an array) and yield the
/// error in its place, so only what it hides is lost.
struct Merge<'b, I> {
    /// Active `(walk, head)` slots in original file order; exhausted slots
    /// are compacted out so scans over many files do not revisit dead walks.
    slots: Vec<(I, Option<Candidate>)>,
    last: Option<Cursor>,
    /// The page's order between boots (`Cursor::order`).
    boots: &'b BootOrder,
}

impl<'b, I: Iterator<Item = Result<Candidate>>> Merge<'b, I> {
    fn new(walks: Vec<I>, boots: &'b BootOrder) -> Self {
        Self {
            slots: walks.into_iter().map(|w| (w, None)).collect(),
            last: None,
            boots,
        }
    }

    /// The head the merge would take next, without taking it; `None` once
    /// every walk is done.
    fn best(&mut self, errors: &mut ReadErrors) -> Option<usize> {
        let last = self.last.as_ref();
        let boots = self.boots;
        self.slots.retain_mut(|(walk, head)| {
            loop {
                if head.is_none() {
                    match walk.next() {
                        Some(Ok(c)) => *head = Some(c),
                        Some(Err(err)) => {
                            errors.add(err);
                            continue;
                        }
                        None => return false,
                    }
                }
                match (head.as_ref(), last) {
                    (Some(h), Some(last)) if !h.location.order(last, boots).is_lt() => {
                        *head = None;
                    }
                    _ => return true,
                }
            }
        });
        // The largest head, compared in file order against the running
        // best, which keeps the earlier file on a tie: real_journal_next's
        // loop, spelled out because the order isn't transitive (std's
        // `min_by`/`max_by` document results for a total order only). Why
        // not itertools' `kmerge_by`: its heap needs a transitive order and
        // has no tie rule.
        let mut best: Option<usize> = None;
        for (i, (_, head)) in self.slots.iter().enumerate() {
            let Some(h) = head else { continue };
            let better = best.is_none_or(|b| {
                self.slots[b]
                    .1
                    .as_ref()
                    .is_some_and(|bh| h.location.order(&bh.location, self.boots).is_gt())
            });
            if better {
                best = Some(i);
            }
        }
        best
    }

    /// Take the head `best` gave.
    fn take(&mut self, best: usize) -> Candidate {
        let c = self.slots[best].1.take().expect("`best` names a head");
        self.last = Some(c.location);
        c
    }
}

/// The newest `n` entries of the merge, oldest first, and whether the
/// merge had another to give (a matching entry older than them).
///
/// At most `held` candidates are kept (the page's held limit): past it the
/// older entries are left out, reported.
fn newest<I>(
    merge: &mut Merge<'_, I>,
    n: usize,
    held: usize,
    held_bytes: usize,
    errors: &mut ReadErrors,
) -> (Vec<Candidate>, bool)
where
    I: Iterator<Item = Result<Candidate>>,
{
    let mut out: Vec<Candidate> = Vec::new();
    let mut items_bytes = 0usize;
    let more = loop {
        let Some(best) = merge.best(errors) else {
            break false;
        };
        if out.len() >= n {
            break true;
        }
        if out.len() >= held {
            errors.add(ReadError::of_page(ReadErrorKind::HeldLimit));
            break true;
        }
        let mut c = merge.take(best);
        cap_candidate_items(&mut c, &mut items_bytes, held_bytes);
        out.push(c);
    };
    out.reverse();
    (out, more)
}

/// What to do with a matching entry met while walking backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Take,
    /// Outside the range wanted: keep walking.
    Skip,
}

/// A walked entry's cursor and (when already read) its DATA item offsets.
pub(crate) type Walked = (Cursor, Option<Box<[u64]>>);

/// A newest-first stream of entry offsets from one file, each with what
/// the stream knows about it.
type Stream<'a, T> = Box<dyn Iterator<Item = Result<(u64, T)>> + 'a>;

/// Several newest-first streams of one file merged into one, newest
/// first; an offset in several streams comes out once, errors between its
/// copies included. Offsets are file order, so the largest is the newest:
/// a total order, which `kmerge_by`'s heap needs. An error sorts first, so
/// it is yielded as soon as a stream meets one; the callers report it and
/// go on. Why not `dedup_by`: it compares neighbours only, and an error
/// can come between two copies of an offset.
/// <https://docs.rs/itertools/0.16.0/itertools/trait.Itertools.html#method.kmerge_by>
fn union<'a, T: 'a>(streams: Vec<Stream<'a, T>>) -> Stream<'a, T> {
    fn key<T>(r: &Result<(u64, T)>) -> u64 {
        r.as_ref().map_or(u64::MAX, |x| x.0)
    }
    let mut last = None;
    Box::new(
        streams
            .into_iter()
            .kmerge_by(|a, b| key(a) > key(b))
            .filter(move |r| match r {
                Ok((off, _)) => last.replace(*off) != Some(*off),
                Err(_) => true,
            }),
    )
}

/// One group's matches in one file, newest first: its driver term's entry
/// list walked backwards, each entry read once and checked against the
/// other terms' DATA offsets ("Reading": multiple matches).
struct Walk<'a, S> {
    f: &'a JournalFile,
    driver: Driver<'a>,
    /// The sequence number a page back seeks below (`walks`), and the
    /// matching entries skipped in a row so far.
    below: Option<u64>,
    skipped: u32,
    /// Per other term, the DATA offsets of its values; the entry must
    /// carry one of each.
    others: Vec<Vec<u64>>,
    step: S,
    /// The last entry read: an older one must end before it.
    end: u64,
}

/// A walk's driving list: one DATA object's (or the file's) entry list,
/// which can seek (`EntriesRev::seek_below`), or several merged
/// (`union`), which don't. One list is walked without the merge's heap,
/// an offset met twice in a row given once, errors between included, as
/// `union` gives it.
enum Driver<'a> {
    One(EntriesRev<'a>, Option<u64>),
    Merged(Stream<'a, ()>),
}

impl<'a> Driver<'a> {
    fn one(list: EntriesRev<'a>) -> Self {
        Self::One(list, None)
    }

    fn next(&mut self) -> Option<Result<(u64, ())>> {
        match self {
            Self::One(it, last) => loop {
                match it.next()? {
                    Ok(off) if last.replace(off) == Some(off) => {}
                    r => return Some(r.map(|off| (off, ()))),
                }
            },
            Self::Merged(it) => it.next(),
        }
    }
}

/// After this many matching entries skipped in a row, a walk with a
/// sequence number to seek below bisects its list for it, once (about 40
/// reads on a list of 400,000): a page back reads every newer matching
/// entry first, one `pread` each, which cost a page 400,000 entries back
/// 0.5 s (perf round 5, item 5). A page near the tail skips fewer and
/// reads as it did. Every entry dropped is one `step` would skip, and
/// the walk has skipped this many already, so `Before`'s and
/// `AtOrBefore`'s flags are set as without the seek.
const SEEK_AFTER: u32 = 64;

impl<S: Fn(&Cursor) -> Step> Iterator for Walk<'_, S> {
    type Item = Result<(u64, Walked)>;

    /// The next older match. An entry that can't be read is yielded as
    /// its error and the walk goes on, as sd-journal's `generic_array_get`
    /// skips a bad entry ("Entry item is bad, skipping over it"). Skipping
    /// is sound for `step`: the next readable entry is checked on its own.
    /// So is an array left out of order (`EntriesRev`): the walk goes on
    /// past it to the older arrays, where a follow stops the file
    /// (Difference 17). `step` is asked about matching entries only, so it
    /// can tell what lies beyond the page's range.
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (off, ()) = match self.driver.next()? {
                Ok(x) => x,
                Err(err) => return Some(Err(err)),
            };
            // Entries never overlap (journald appends): checked before the
            // body is read, so a corrupt size can't make each entry read
            // the rest of the file.
            let e = match self.f.entry_before(off, self.end) {
                Ok(e) => e,
                Err(err) => return Some(Err(err)),
            };
            self.end = off;
            let matches = self
                .others
                .iter()
                .all(|alts| alts.iter().any(|o| e.items.contains(o)));
            if !matches {
                continue;
            }
            let location = location(self.f, &e);
            match (self.step)(&location) {
                Step::Take => {
                    self.skipped = 0;
                    return Some(Ok((off, (location, Some(e.items.into_boxed_slice())))));
                }
                Step::Skip => {
                    self.skipped = self.skipped.saturating_add(1);
                    if self.skipped == SEEK_AFTER
                        && let (Some(below), Driver::One(list, _)) = (self.below, &mut self.driver)
                    {
                        let f = self.f;
                        list.seek_below(&mut |off| f.entry(off).ok().map(|e| e.seqnum > below));
                    }
                }
            }
        }
    }
}

/// One file's matches for `groups` and `step`, newest first, read lazily:
/// one walk per group, driven from the term with the fewest entries, the
/// groups' matches merged. A term that ORs several values of one field
/// drives through the union of their entry lists. Every term is looked up
/// in the file's hash table first; a term with no DATA object here means
/// its group can't match in this file, and one that can't be looked up
/// leaves its group out, reported in `errors`: the other groups still
/// match. Since the walk drives from the DATA objects' own entry lists, an
/// entry journald was cut off from linking there isn't found through them
/// (Difference 12: the tail shows one copy of an entry written again).
///
/// For a filtered query, the file's header is then read again
/// (`reread`): the entries it finds the walk can show (in its driving
/// term's lists by then) join the walk, an offset met twice taken once,
/// and the count returned is the one the page hands over.
fn file_walk<'a, S>(
    f: &'a JournalFile,
    groups: &[Group],
    step: S,
    below: Option<u64>,
    errors: &mut ReadErrors,
) -> (Stream<'a, Walked>, u64)
where
    S: Fn(&Cursor) -> Step + Copy + 'a,
{
    fn offsets(it: EntriesRev<'_>) -> Stream<'_, ()> {
        Box::new(it.map(|r| r.map(|off| (off, ()))))
    }
    let walk = |driver, others| -> Stream<'a, Walked> {
        Box::new(Walk {
            f,
            driver,
            below,
            skipped: 0,
            others,
            step,
            end: u64::MAX,
        })
    };
    let mut walks: Vec<Stream<'a, Walked>> = Vec::new();
    if groups.is_empty() {
        walks.push(walk(Driver::one(f.all_entries_rev()), Vec::new()));
    }
    let mut known = Known::default();
    'groups: for (g, group) in groups.iter().enumerate() {
        let mut resolved: Vec<Vec<DataRef>> = Vec::new();
        for term in group {
            let mut refs = Vec::new();
            for payload in term {
                match f.find_data(payload) {
                    Ok(Some(d)) => refs.push(d),
                    Ok(None) => {}
                    Err(err) => {
                        errors.add(err);
                        known.failed.insert(g);
                        continue 'groups;
                    }
                }
            }
            if refs.is_empty() {
                continue 'groups;
            }
            resolved.push(refs);
        }
        let Some(driver) = driver(&resolved) else {
            continue;
        };
        known.drivers.insert(g, driver);
        let lists = if let [one] = resolved[driver].as_slice() {
            Driver::one(f.entries_of_rev(one))
        } else {
            Driver::Merged(union(
                resolved[driver]
                    .iter()
                    .map(|d| offsets(f.entries_of_rev(d)))
                    .collect(),
            ))
        };
        let others = resolved
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != driver)
            .map(|(_, r)| r.iter().map(|d| d.offset).collect())
            .collect();
        walks.push(walk(lists, others));
    }
    let again = reread(f, groups, &known, errors);
    if !again.extras.is_empty() {
        // Already matched by their items; newest first, as the walks go,
        // and through the page's step like every other match.
        walks.push(Box::new(again.extras.into_iter().rev().filter_map(
            move |(off, location)| match step(&location) {
                Step::Take => Some(Ok((off, (location, None)))),
                Step::Skip => None,
            },
        )));
    }
    let stream = if walks.len() == 1 {
        walks.pop().expect("checked len == 1")
    } else {
        union(walks)
    };
    (stream, again.n_entries)
}

/// A group's driving term: the one with the fewest entries, whose lists a
/// walk reads, the other terms checked by the entry's items. `None` for a
/// group of no terms.
pub(crate) fn driver(terms: &[Vec<DataRef>]) -> Option<usize> {
    terms
        .iter()
        .enumerate()
        // The counts come from the file: saturate, don't overflow.
        .min_by_key(|(_, r)| r.iter().fold(0u64, |a, d| a.saturating_add(d.n_entries)))
        .map(|(i, _)| i)
}

/// What a file's lookups met, for its second header read (`reread`): the
/// groups a lookup failed in (already reported, and left out), and per
/// group walked, its driving term (`driver`).
#[derive(Debug, Default)]
pub(crate) struct Known {
    pub(crate) failed: HashSet<usize>,
    pub(crate) drivers: HashMap<usize, usize>,
}

/// A filtered page's second look at one file.
#[derive(Debug)]
pub(crate) struct Reread {
    /// The entry count the page hands over (`PageEnd`).
    pub(crate) n_entries: u64,
    /// The main-list entries from the first count's newest one up to the
    /// second count that match the query by their items and that the
    /// group's driving term's lists hold by the second read, oldest first,
    /// with their locations.
    pub(crate) extras: Vec<(u64, Cursor)>,
}

/// A filtered page's second header read of `f` (journal spec decision
/// 13), made after every lookup of `groups` (`known`). journald links an
/// entry into the main list and raises the header's count before it links
/// the entry into its values' lists (journal-file.c
/// `journal_file_link_entry`; docs/platform-notes/systemd-journal.md), so
/// every entry the lookups' lists hold is counted by this read (n1), and
/// every entry below the first read's newest (n0-1) was already in all its
/// lists. The entries from n0-1 to n1-1 are read here: the newest entry
/// the first read counted, which journald may not have linked into its
/// lists yet, and those written during the page. Every value of the query
/// is looked up again (a value first written during the page had no DATA
/// object at its lookup), and an entry that matches by its items is added
/// to the page only where the walk can show it: a group's driving term's
/// lists hold it now (the walk reads those, the other terms by items), or,
/// for a group the walk had nothing to walk in, every term's. `PageEnd`
/// then holds n1, and the follow goes on from there.
///
/// An entry that carries the query's values but isn't in their lists yet
/// can only be the newest n1 counts, on a live file (the link order): the
/// page doesn't show it, and hands over its index instead, so the follow
/// reads it by its items, as it reads every entry. One journald will never
/// link (it died, or the link failed) is then the follow's to show, as
/// Difference 12 says. An older one, which journald moved on from, was cut
/// off for good: neither shows it.
///
/// Not for an unfiltered query (it reads no value list), nor a sealed file,
/// whose count is final: reading its newest entry again would show an entry
/// journald was cut off from linking (Difference 12). When the second read
/// fails, or the main list doesn't give every entry up to n1, the page hands
/// over at n0 with nothing added, as it did before.
pub(crate) fn reread(
    f: &JournalFile,
    groups: &[Group],
    known: &Known,
    errors: &mut ReadErrors,
) -> Reread {
    let n0 = f.header.n_entries;
    let first = || Reread {
        n_entries: n0,
        extras: Vec::new(),
    };
    if groups.is_empty() || f.sealed() {
        return first();
    }
    #[cfg(any(test, feature = "testing"))]
    crate::testing::seam::before_second_read(&f.path);
    // The two silent fallbacks below happen only on a file that isn't
    // journald's live one (journald writes each main-list item before it
    // raises the count, and never lowers it): one cut short or replaced in
    // place, whose walk reports the damage itself.
    let (n1, head) = match f.count_now() {
        Ok((n1, head)) if n1 >= n0 => (n1, head),
        Ok(_) => return first(),
        Err(e) => {
            errors.add(e);
            return first();
        }
    };
    let from = n0.saturating_sub(1);
    let offsets = match f.entries_between(&mut None, from, (n1, head)) {
        Ok(o) if o.len() as u64 == n1 - from && o.iter().all(|&off| f.plausible_entry(off)) => o,
        Ok(_) => return first(),
        Err(e) => {
            errors.add(e);
            return first();
        }
    };
    // Per group, per term, its values' DATA objects as they are now, looked
    // up again: their lists as journald has linked them by this read; with
    // the group's driving term, where the walk walked one.
    let mut wanted: Vec<(Vec<Vec<DataRef>>, Option<usize>)> = Vec::new();
    'groups: for (g, group) in groups.iter().enumerate() {
        if known.failed.contains(&g) {
            continue;
        }
        let mut terms = Vec::new();
        for term in group {
            let mut values = Vec::new();
            for payload in term {
                match f.find_data(payload) {
                    Ok(Some(d)) => values.push(d),
                    Ok(None) => {}
                    Err(e) => {
                        // Repeat rather than lose: the follow reads from n0.
                        errors.add(e);
                        return first();
                    }
                }
            }
            if values.is_empty() {
                continue 'groups;
            }
            terms.push(values);
        }
        wanted.push((terms, known.drivers.get(&g).copied()));
    }
    let mut extras = Vec::new();
    let mut n_entries = n1;
    if !wanted.is_empty() {
        for (index, off) in (from..).zip(offsets) {
            let e = match f.entry(off) {
                Ok(e) => e,
                Err(err) => {
                    errors.add(err);
                    return first();
                }
            };
            let carries = |d: &DataRef| e.items.contains(&d.offset);
            let by_items =
                |terms: &[Vec<DataRef>]| terms.iter().all(|values| values.iter().any(carries));
            let mut in_lists = |values: &[DataRef]| {
                values
                    .iter()
                    .any(|d| carries(d) && lists(f, d, off, errors))
            };
            if !wanted.iter().any(|(terms, _)| by_items(terms)) {
                continue;
            }
            // What the walk can show: a group it walked, through its driving
            // term's lists, the others matched by items; one it couldn't
            // (a value first written during the page), through every
            // term's, as journalctl's match finds it.
            let listed = wanted.iter().any(|(terms, driver)| {
                by_items(terms)
                    && match driver {
                        Some(t) => in_lists(&terms[*t]),
                        None => terms.iter().all(|values| in_lists(values)),
                    }
            });
            if listed {
                extras.push((off, location(f, &e)));
            } else if index + 1 == n1 {
                // Counted, not linked yet (or never: a journald that died,
                // a link cut off). The follow reads it by its items.
                n_entries = index;
            }
        }
    }
    Reread { n_entries, extras }
}

/// Whether the DATA object `d`'s list, as read now, holds `entry`: an
/// offset bisect (journal-file.c `generic_array_bisect`) that lands on it.
/// A bisect a zero item or a bad entry cuts short or refuses doesn't,
/// unreported, as the walks pass a zero over without reporting it and read
/// such a list from its head (Difference 8); one the system's error stops
/// doesn't either, and that error is reported.
fn lists(f: &JournalFile, d: &DataRef, entry: u64, errors: &mut ReadErrors) -> bool {
    let probe = Probe {
        key: Key::Offset,
        needle: entry,
    };
    let mut met = Met::default();
    let found = f.bisect_list(
        &EntryList::of_data(d),
        probe,
        &mut ChainCache::default(),
        &mut met,
    );
    match found {
        Ok(found) => found.is_some_and(|found| found.offset == entry),
        Err(e) if e.is_io() => {
            errors.add(e);
            false
        }
        Err(_) => false,
    }
}

/// The DATA payloads one page has read, keyed by (file index, offset): a
/// field, `None` for a payload without `=` (skipped), the objects that
/// failed, so another entry listing one isn't decoded again, and those
/// that went over what was left (`over`), with the most room each went
/// over: an object needs more than that, so an entry meeting it with no
/// more room left is refused without decoding it again, and a page
/// skipping several such entries decodes the object once. One that went
/// over the whole limit can never fit.
///
/// The keys hash with foldhash's `RandomState`, hashbrown's default
/// (<https://docs.rs/foldhash/0.2.0/foldhash/fast/struct.RandomState.html>):
/// std's `SipHash` was a tenth of a whole-log search's user time (perf round
/// 3). It is seeded per map, as std's is: the offsets come from the
/// file, so a crafted file can't aim its keys at one bucket.
#[derive(Default)]
pub(crate) struct Payloads {
    fields: HashMap<(usize, u64), Option<Field>, RandomState>,
    failed: HashSet<(usize, u64), RandomState>,
    over: HashMap<(usize, u64), usize, RandomState>,
    kept: Kept,
}

/// What a scan keeps from step to step: the decompression buffers and
/// the known objects of other fields (`None`: every field is wanted, a
/// page's or a follow's).
#[derive(Default)]
struct Kept {
    scratch: DecompressScratch,
    others: Option<Others>,
}

/// The most objects [`Others`] holds: the fields a service's entries
/// share are some tens a file, and 4,096 keys take 140 KB.
const OTHERS: usize = 4096;

/// The DATA objects a scan read whole and found to hold another
/// field, by (file index, offset): passed over in the entries after. An
/// object that failed isn't among them. Emptied when full, so a field
/// with a value for each entry can't grow it: the shared ones are read
/// once more, which costs less than keeping an order of use (why not
/// `lru`).
#[derive(Default)]
struct Others(HashSet<(usize, u64), RandomState>);

impl Others {
    fn add(&mut self, object: (usize, u64)) {
        if self.0.len() == OTHERS {
            self.0.clear();
        }
        self.0.insert(object);
    }
}

impl Payloads {
    /// An empty cache, going on with what a step before it kept.
    fn with_kept(kept: Kept) -> Self {
        Self {
            kept,
            ..Self::default()
        }
    }

    /// Drop what file `file` read: the follow's, after it skipped an entry
    /// over its whole limit, the only one that file read so far.
    pub(crate) fn forget(&mut self, file: usize) {
        self.fields.retain(|&(f, _), _| f != file);
    }

    /// The payload bytes the cache holds.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.fields
            .values()
            .flatten()
            .map(|f| f.payload.len())
            .sum()
    }
}

/// `kind` met reading entry `seqnum`'s fields.
fn in_fields(seqnum: u64, err: ReadError) -> ReadError {
    ReadError {
        kind: crate::file::in_context(&format!("entry {seqnum}'s fields"), err.kind),
        path: err.path,
    }
}

/// An entry's fields, each DATA object read once through `payloads`
/// within the page's `left` bytes, which every read spends (`OverLimit`
/// when they run out). Each field held spends its own size too, so an
/// entry listing one cached object millions of times is bounded as well.
pub(crate) fn record(
    f: &JournalFile,
    e: &Entry,
    payloads: &mut Payloads,
    file: usize,
    left: &mut usize,
) -> Result<Record> {
    record_items(f, location(f, e), &e.items, payloads, file, left)
}

fn record_items(
    f: &JournalFile,
    cursor: Cursor,
    items: &[u64],
    payloads: &mut Payloads,
    file: usize,
    left: &mut usize,
) -> Result<Record> {
    // A scan's records hold their messages alone.
    let messages = payloads.kept.others.is_some();
    let mut fields = Vec::with_capacity(if messages { 1 } else { items.len() });
    for &item in items {
        if let Some(others) = &payloads.kept.others
            && others.0.contains(&(file, item))
        {
            continue;
        }
        if payloads.failed.contains(&(file, item)) {
            return Err(f.error(crate::KnownBad { item }.into()));
        }
        let allowed = *left;
        let field = match payloads.fields.entry((file, item)) {
            hash_map::Entry::Occupied(o) => o.into_mut(),
            hash_map::Entry::Vacant(v) => {
                // It needs more than the room it went over before.
                if payloads
                    .over
                    .get(&(file, item))
                    .is_some_and(|&room| allowed <= room)
                {
                    let over = ReadErrorKind::OverLimit {
                        context: format!("data {item:#x} (read before)"),
                        over: crate::OverLimit { limit: allowed },
                    };
                    return Err(in_fields(cursor.seqnum, f.error(over)));
                }
                match f.data_payload_spending_with(item, left, &mut payloads.kept.scratch) {
                    Ok(p) => {
                        if let Some(others) = &mut payloads.kept.others
                            && !p.starts_with(b"MESSAGE=")
                        {
                            others.add((file, item));
                            continue;
                        }
                        v.insert(Field::new(p))
                    }
                    Err(err) => {
                        if err.is_over_limit() {
                            let room = payloads.over.entry((file, item)).or_default();
                            *room = (*room).max(allowed);
                        } else {
                            payloads.failed.insert((file, item));
                        }
                        return Err(in_fields(cursor.seqnum, err));
                    }
                }
            }
        };
        let Some(rest) = left.checked_sub(std::mem::size_of::<Field>()) else {
            let allowed = *left;
            *left = 0;
            let over = ReadErrorKind::OverLimit {
                context: String::new(),
                over: crate::OverLimit { limit: allowed },
            };
            return Err(in_fields(cursor.seqnum, f.error(over)));
        };
        *left = rest;
        fields.extend(field.clone());
    }
    Ok(Record { cursor, fields })
}

#[cfg(test)]
mod tests;
