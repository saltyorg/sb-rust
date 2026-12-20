//! One journal file, read with `pread` only (no mmap, so a file truncated
//! under us is an I/O error, never SIGBUS). Layouts are systemd v255's
//! src/libsystemd/sd-journal/journal-def.h; the rules are
//! <https://systemd.io/JOURNAL_FILE_FORMAT/>. Every offset and size read from
//! the file is checked before use: a file journald is still writing may be
//! inconsistent for a moment ("Concurrency").
//!
//! Why our own reader (ADR-013, from proto-journal's evidence): sdjournal
//! skips `.journal~` files silently, can lose a follow on a rotation race
//! and carries a `RustSec` advisory through ruzstd; netdata's
//! systemd-journal-sdk maps files with mmap and a SIGBUS handler and links
//! the C zstd library; the libsystemd `systemd` crate couldn't link into
//! the static musl binary sb was then. sb is a glibc build now (ADR-020),
//! and still links nothing from libsystemd: plan decision 27's reasons
//! (`unsafe` for `sd_journal_step_one`, entries lost across a flush,
//! SIGBUS) don't depend on musl. Fields are read with `from_le_bytes` at
//! checked offsets rather than zerocopy or binrw: neither is in the tree,
//! and their derived casts sit badly with `forbid(unsafe_code)`.
//!
//! Re-exported by `testing` (the feature), for the tools (journal spec,
//! Project Structure); the library's own API is the crate root's.

use crate::open::{Blocks, Handle, Opener};
use crate::{OverLimit, ReadError, ReadErrorKind, hash};
use std::borrow::Cow;
use std::cell::Cell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

type Result<T, E = ReadError> = std::result::Result<T, E>;

pub const SIGNATURE: &[u8; 8] = b"LPKSHHRH";

pub const INCOMPAT_XZ: u32 = 1 << 0;
pub const INCOMPAT_LZ4: u32 = 1 << 1;
pub const INCOMPAT_KEYED_HASH: u32 = 1 << 2;
pub const INCOMPAT_ZSTD: u32 = 1 << 3;
pub const INCOMPAT_COMPACT: u32 = 1 << 4;

/// The incompatible flags the supported releases' journald writes
/// (22.04: systemd 249, 24.04: 255, 26.04: 259). An unknown bit is a hard
/// error naming the file, never a silent skip: a new LTS adds its flags
/// here deliberately.
pub const INCOMPAT_KNOWN: u32 =
    INCOMPAT_XZ | INCOMPAT_LZ4 | INCOMPAT_KEYED_HASH | INCOMPAT_ZSTD | INCOMPAT_COMPACT;

/// `STATE_ARCHIVED` (journal-def.h): `Header::archived`.
const STATE_ARCHIVED: u8 = 2;
/// `HEADER_COMPATIBLE_TAIL_ENTRY_BOOT_ID` (journal-def.h): the header's
/// `tail_entry_boot_id` is written only when an entry is appended, so it
/// goes with `tail_entry_monotonic`.
pub(crate) const COMPATIBLE_TAIL_ENTRY_BOOT_ID: u32 = 1 << 1;

pub(crate) const OBJECT_DATA: u8 = 1;
const OBJECT_FIELD: u8 = 2;
pub(crate) const OBJECT_ENTRY: u8 = 3;
pub(crate) const OBJECT_ENTRY_ARRAY: u8 = 6;

pub(crate) const COMPRESSED_XZ: u8 = 1 << 0;
pub(crate) const COMPRESSED_LZ4: u8 = 1 << 1;
pub(crate) const COMPRESSED_ZSTD: u8 = 1 << 2;

/// systemd's own limit on one DATA object (`DATA_SIZE_MAX` in journal-def.h,
/// main branch: 768 MiB, sized for coredumps stored in the journal; the
/// smaller values there are for fuzzing builds). A larger decompressed
/// payload is corruption or a bomb.
pub(crate) const DATA_SIZE_MAX: usize = 768 * 1024 * 1024;

/// systemd's limit on one ENTRY object (`ENTRY_SIZE_MAX`, same header:
/// 770 MiB). An entry holds only item offsets, so this is a loose bound;
/// the arena bound in `object` is the tight one.
const ENTRY_SIZE_MAX: u64 = 770 * 1024 * 1024;

/// Our own bound on the values one field lookup walks (`field_values`),
/// not a journald value: a file holds one `_BOOT_ID` value per boot it
/// saw, and a crafted list of millions would be read and held. Past it the
/// lookup is refused, and the cursor's seek falls back to journalctl's.
const FIELD_VALUES_MAX: usize = 65_536;

/// Our own bound on xz decoder memory, not a journald value: journald
/// compresses with explicit LZMA2 options and a 1 MiB dictionary
/// (compress.c, `compress_blob_xz`), so 64 MiB is ample and still bounds what
/// a corrupt stream header can claim (journal spec, Difference 6).
const XZ_MEM_LIMIT_KB: u32 = 64 * 1024;

/// The largest zstd window decoded: ruzstd's own default maximum
/// (`MAXIMUM_ALLOWED_WINDOW_SIZE`, 128 MiB), kept when a frame's content
/// would allow more (journal spec, Difference 5). journald's one-shot
/// `ZSTD_compress` frames have windows of a few MiB at most.
const ZSTD_WINDOW_MAX: u64 = 128 << 20;

/// Largest zstd window whose `FrameDecoder` scratch buffers are reused across
/// DATA objects; larger frames use a one-shot decoder so one big object
/// cannot pin megabytes of window memory in `DecompressScratch`.
const ZSTD_REUSE_WINDOW_MAX: u64 = 256 * 1024;

/// Maximum initial capacity pre-allocated for a decompressed payload before
/// reading it, so a corrupt header claiming a large size does not allocate
/// megabytes before decoding fails.
const DECOMPRESS_PREALLOC_CAP: usize = 64 * 1024;

/// Reusable decompression buffers owned by a page, scan, or follow poll
/// (`Payloads`), avoiding per-object `FrameDecoder` and 64 KiB chunk buffer
/// allocations without global statics (`M-AVOID-STATICS`).
#[derive(Default)]
pub(crate) struct DecompressScratch {
    zstd: Option<ruzstd::decoding::FrameDecoder>,
    chunk: Vec<u8>,
}

/// Format a 128-bit id as 32 lowercase hex digits directly into a formatter
/// without allocating a `String`.
pub(crate) struct HexId<'a>(pub(crate) &'a [u8; 16]);

impl std::fmt::Display for HexId<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut buf = [0u8; 32];
        // <https://docs.rs/hex/0.4.3/hex/fn.encode_to_slice.html>: 16 input
        // bytes always fill 32 lowercase ASCII hex bytes.
        hex::encode_to_slice(self.0, &mut buf).expect("16 bytes encode to 32 hex bytes");
        let s = std::str::from_utf8(&buf).expect("hex digits are ASCII");
        f.write_str(s)
    }
}

/// Bytes read at once for an entry or DATA object: one `pread` covers
/// a typical one whole (an entry of 22 regular items is 416 bytes), and
/// a larger one costs a second read for the rest.
const READ_GUESS_LEN: usize = 1024;
const READ_GUESS: u64 = READ_GUESS_LEN as u64;

const OBJECT_HEADER_LEN: usize = 16;
pub(crate) const OBJECT_HEADER: u64 = OBJECT_HEADER_LEN as u64;
pub(crate) const ENTRY_HEADER: u64 = 64;
const DATA_HEADER_LEN: usize = 64;
pub(crate) const DATA_HEADER: u64 = DATA_HEADER_LEN as u64;
const DATA_HEADER_COMPACT_LEN: usize = 72;
const DATA_HEADER_COMPACT: u64 = DATA_HEADER_COMPACT_LEN as u64;
/// An entry array's head: its object header and next link.
const ENTRY_ARRAY_HEADER_LEN: usize = 24;
const ENTRY_ARRAY_HEADER: u64 = ENTRY_ARRAY_HEADER_LEN as u64;

/// The header fields this reader uses (journal-def.h `struct Header`).
#[derive(Debug, Clone)]
pub struct Header {
    /// `compatible_flags`: only `COMPATIBLE_TAIL_ENTRY_BOOT_ID` is read.
    pub compatible: u32,
    pub incompatible: u32,
    /// `STATE_OFFLINE`, `STATE_ONLINE` or `STATE_ARCHIVED` ("Header").
    pub state: u8,
    pub file_id: [u8; 16],
    /// The machine that wrote the file: the boot table compares boots of
    /// one machine only (`JournalFile::tail`).
    pub machine_id: [u8; 16],
    /// The boot id of the newest entry, kept with `tail_entry_monotonic`
    /// only under `COMPATIBLE_TAIL_ENTRY_BOOT_ID`.
    pub tail_entry_boot_id: [u8; 16],
    pub seqnum_id: [u8; 16],
    /// `header_size`: where the arena starts.
    pub size: u64,
    pub arena_size: u64,
    pub data_hash_table_offset: u64,
    pub data_hash_table_size: u64,
    pub field_hash_table_offset: u64,
    pub field_hash_table_size: u64,
    /// The last object appended.
    pub tail_object_offset: u64,
    pub n_entries: u64,
    pub entry_array_offset: u64,
    pub tail_entry_realtime: u64,
    pub tail_entry_monotonic: u64,
    /// The newest entry, `None` in a header too short to hold the field
    /// (journald before 254: `JOURNAL_HEADER_CONTAINS`, journal-file.h).
    pub tail_entry_offset: Option<u64>,
}

impl Header {
    #[must_use]
    pub fn compact(&self) -> bool {
        self.incompatible & INCOMPAT_COMPACT != 0
    }
    #[must_use]
    pub fn keyed(&self) -> bool {
        self.incompatible & INCOMPAT_KEYED_HASH != 0
    }
    /// Archived files are never written again ("Header": a writer only
    /// appends to a file in `STATE_OFFLINE`, after setting it online).
    #[must_use]
    pub fn archived(&self) -> bool {
        self.state == STATE_ARCHIVED
    }
}

/// A file's newest entry for sd-journal's boot table (`JournalFile::tail`):
/// its boot, times and machine id (the header's, or the entry's own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tail {
    pub(crate) boot_id: [u8; 16],
    pub(crate) monotonic: u64,
    pub(crate) realtime: u64,
    pub(crate) machine_id: [u8; 16],
}

/// Where a tail's times come from (`JournalFile::tail`).
#[derive(Debug)]
enum TailSource<'a> {
    /// An entry, which on 259.9 also names the machine.
    Entry(Cow<'a, Entry>),
    /// An archived file's header.
    Header,
}

/// The field a tail entry names its machine by, and its payload's
/// length: the name, `=` and 32 hex digits.
const MACHINE_ID_FIELD: &[u8] = b"_MACHINE_ID=";
const MACHINE_ID_PAYLOAD: usize = MACHINE_ID_FIELD.len() + 32;

/// What one item of a tail entry says of the machine
/// (`JournalFile::entry_machine_id`).
#[derive(Debug)]
enum MachineItem {
    /// Another field.
    Other,
    /// A `_MACHINE_ID=` field: its id, `None` when it isn't a valid one.
    Named(Option<[u8; 16]>),
}

/// One entry's fixed fields and the offsets of its DATA objects.
#[derive(Debug, Clone)]
pub struct Entry {
    pub seqnum: u64,
    pub realtime: u64,
    pub monotonic: u64,
    pub boot_id: [u8; 16],
    pub xor_hash: u64,
    pub items: Vec<u64>,
}

/// A DATA object's entry list: the first entry in-line, then a chain of
/// entry arrays (journal-def.h `DataObject`).
#[derive(Debug, Clone, Copy)]
pub struct DataRef {
    pub offset: u64,
    pub n_entries: u64,
    pub entry_offset: u64,
    pub entry_array_offset: u64,
}

#[derive(Debug)]
pub struct JournalFile {
    pub path: PathBuf,
    /// The open file's device and inode: a page's end names the files it
    /// read by it, and a follow keeps the file by it across a rename
    /// (rotation) and past its deletion (vacuum).
    pub inode: (u64, u64),
    file: Handle,
    pub header: Header,
    /// Where objects may lie: size + `arena_size`, capped by the
    /// file's length. It grows when a read reaches past it (`within`).
    limit: Cell<u64>,
    /// The output limit an entry must fit to be read (`bound_entries`).
    output: Cell<usize>,
    /// The scan's shared blocks and this file's number among its files,
    /// when its object reads go through them (`read_in_blocks`).
    blocks: Option<(Arc<Mutex<Blocks>>, usize)>,
}

impl JournalFile {
    /// Open the file at `path` and read its header, with an opener of its
    /// own (the tools and tests; a page opens through its journal's).
    ///
    /// # Errors
    ///
    /// As `open_with`.
    #[cfg(any(test, feature = "testing"))]
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, &Opener::default())
    }

    /// Open the file at `path` through `opener` (safely: `crate::open`) and
    /// read its header.
    ///
    /// # Errors
    ///
    /// The file can't be opened (a symlink, not a regular file, or the
    /// system's error) or read, isn't a journal file, has an incompatible
    /// flag this reader doesn't know, or a bad header size.
    pub(crate) fn open_with(path: &Path, opener: &Opener) -> Result<Self> {
        let file = opener.open(path).map_err(|kind| ReadError {
            path: Some(path.to_path_buf()),
            kind,
        })?;
        let mut jf = Self {
            path: path.to_path_buf(),
            inode: file.inode(),
            file,
            header: empty_header(),
            limit: Cell::new(0),
            output: Cell::new(usize::MAX),
            blocks: None,
        };
        jf.refresh()?;
        Ok(jf)
    }

    /// Re-read the header: journald grows the file and links in new
    /// entries while we read.
    ///
    /// # Errors
    ///
    /// As `open`, for the header read again.
    pub fn refresh(&mut self) -> Result<()> {
        let mut buf = [0u8; 272];
        let n = read_up_to(&self.file, &mut buf, 0).map_err(|e| self.io("read the header", e))?;
        // The length after the header: journald grows the file before it
        // raises arena_size and links objects into the new space
        // (journal_file_allocate), so a length read first could be older
        // than the header and cut off entries it counts.
        let len = self
            .file
            .metadata()
            .map_err(|e| self.io("metadata", e))?
            .len();
        let h = self.parse_header(&buf, n, len)?;
        self.limit.set(h.size.saturating_add(h.arena_size).min(len));
        self.header = h;
        Ok(())
    }

    /// The header in `buf`'s first `n` bytes, read before the file's
    /// length was `len`.
    fn parse_header(&self, buf: &[u8; 272], n: usize, len: u64) -> Result<Header> {
        self.check(n >= 208, || "header too short".into())?;
        self.check(&buf[0..8] == SIGNATURE, || "not a journal file".into())?;
        let incompatible = le32(buf, 12);
        // A flag this sb doesn't know: a systemd newer than the releases
        // it was built for wrote the file (the scheduled matrix's rows and
        // canaries look for a new release's flags first: rules.rs
        // RELEASES, journal-matrix.yml). The way out is a newer sb, said
        // plainly.
        let unknown = incompatible & !INCOMPAT_KNOWN;
        self.check(unknown == 0, || {
            format!(
                "its format is newer than this sb understands \
                 (incompatible flags {incompatible:#x}, unknown {unknown:#x}): a newer sb is needed to read it"
            )
        })?;
        let size = le64(buf, 88);
        let h = Header {
            compatible: le32(buf, 8),
            incompatible,
            state: buf[16],
            file_id: id(buf, 24),
            machine_id: id(buf, 40),
            tail_entry_boot_id: id(buf, 56),
            seqnum_id: id(buf, 72),
            size,
            arena_size: le64(buf, 96),
            data_hash_table_offset: le64(buf, 104),
            data_hash_table_size: le64(buf, 112),
            field_hash_table_offset: le64(buf, 120),
            field_hash_table_size: le64(buf, 128),
            tail_object_offset: le64(buf, 136),
            n_entries: le64(buf, 152),
            entry_array_offset: le64(buf, 176),
            tail_entry_realtime: le64(buf, 192),
            tail_entry_monotonic: le64(buf, 200),
            // `JOURNAL_HEADER_CONTAINS(h, tail_entry_offset)`: the field
            // ends at 272, the header's whole size; and only if it was
            // read: the file can grow to its header's size between the
            // read and the length.
            tail_entry_offset: (size >= 272 && n >= 272).then(|| le64(buf, 264)),
        };
        self.check(h.size >= 208 && h.size <= len, || "bad header size".into())?;
        Ok(h)
    }

    /// Whether journald will never write the file again: archived, or
    /// renamed to `.journal~` by a journald that found it dirty. Its
    /// count, read after the seal, is final.
    pub(crate) fn sealed(&self) -> bool {
        self.header.archived() || self.path.extension().is_some_and(|x| x == "journal~")
    }

    /// The header's entry count and main entry list now, as (`n_entries`,
    /// `entry_array_offset`), read again without replacing `header`: a
    /// filtered page's second header read (journal spec decision 13). The
    /// list's head is read too, as a file with no entries at the first read
    /// had none. The arena's bound is raised to what this header gives, as
    /// `refresh` sets it (the length read after the header), so the entries
    /// it counts can be read.
    ///
    /// # Errors
    ///
    /// The system's, from `pread` or `fstat`, or a header that is no longer
    /// a journal file's.
    pub(crate) fn count_now(&self) -> Result<(u64, u64)> {
        let mut buf = [0u8; 184];
        self.file
            .read_exact_at(&mut buf, 0)
            .map_err(|e| self.io("read the header", e))?;
        self.check(&buf[0..8] == SIGNATURE, || "not a journal file".into())?;
        let len = self
            .file
            .metadata()
            .map_err(|e| self.io("metadata", e))?
            .len();
        let limit = self.header.size.saturating_add(le64(&buf, 96)).min(len);
        if limit > self.limit.get() {
            self.limit.set(limit);
        }
        Ok((le64(&buf, 152), le64(&buf, 176)))
    }

    /// The open file's metadata (its link count tells the follow a
    /// deleted file).
    ///
    /// # Errors
    ///
    /// The system's, from `fstat`.
    pub fn metadata(&self) -> std::io::Result<std::fs::Metadata> {
        self.file.metadata()
    }

    /// This file's error of `kind`.
    pub(crate) fn error(&self, kind: ReadErrorKind) -> ReadError {
        ReadError {
            path: Some(self.path.clone()),
            kind,
        }
    }

    fn io(&self, context: &str, source: std::io::Error) -> ReadError {
        self.error(ReadErrorKind::Io {
            context: context.to_owned(),
            source,
        })
    }

    /// `Ok` when `ok`, else corruption with the message `what` gives.
    fn check(&self, ok: bool, what: impl FnOnce() -> String) -> Result<()> {
        if ok {
            Ok(())
        } else {
            Err(self.error(ReadErrorKind::Corrupt(what())))
        }
    }

    fn to_usize(&self, v: u64) -> Result<usize> {
        usize_of(v).map_err(|k| self.error(k))
    }

    /// Whether `len` bytes at `offset` lie in the arena. journald goes on
    /// appending while we read, and links read live (an entry list, a
    /// hash chain) can name objects past the arena as it was when the
    /// header was read: before refusing, re-read the arena size and the
    /// file's length once and grow the limit, as sd-journal re-stats in
    /// `journal_file_move_to` before returning -EADDRNOTAVAIL (journal-file.c,
    /// v255).
    fn within(&self, offset: u64, len: u64) -> bool {
        let fits = |limit: u64| {
            offset >= self.header.size && offset.checked_add(len).is_some_and(|end| end <= limit)
        };
        if fits(self.limit.get()) {
            return true;
        }
        // Growth can't help an offset inside the header.
        if offset < self.header.size {
            return false;
        }
        let mut arena = [0u8; 8];
        let grown = self.file.read_exact_at(&mut arena, 96).is_ok()
            && self.file.metadata().is_ok_and(|m| {
                let limit = self
                    .header
                    .size
                    .saturating_add(u64::from_le_bytes(arena))
                    .min(m.len());
                if limit > self.limit.get() {
                    self.limit.set(limit);
                }
                true
            });
        grown && fits(self.limit.get())
    }

    /// Fill `buf` from `offset`, inside the arena.
    fn read_into(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let len = buf.len() as u64;
        self.check(self.within(offset, len), || {
            format!("offset {offset:#x}+{len} outside the arena")
        })?;
        match &self.blocks {
            Some((blocks, id)) => blocks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read_exact_at(&self.file, *id, buf, offset),
            None => self.file.read_exact_at(buf, offset),
        }
        .map_err(|e| self.io(&format!("read at {offset:#x}"), e))
    }

    /// Read `len` bytes at `offset`, inside the arena.
    fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; self.to_usize(len)?];
        self.read_into(offset, &mut buf)?;
        Ok(buf)
    }

    /// The object reads of a sealed file through `blocks`, a scan's
    /// blocks shared by its files, as its file number `id`
    /// (`Journal::scan`); other files keep a pread per object. The header
    /// reads (`refresh`, `count_now`, the arena's growth in `within`)
    /// always go to the file.
    ///
    /// Why sealed only: journald updates objects in place as it appends
    /// (a DATA object's count and list, an entry array's items and next
    /// link). A block read early would hand a later read an older state
    /// than the reads around it, such as a count read since with a list
    /// read before, which looks like a chain cut short. A sealed file is
    /// never written again.
    pub(crate) fn read_in_blocks(&mut self, blocks: &Arc<Mutex<Blocks>>, id: usize) {
        if self.sealed() {
            self.blocks = Some((Arc::clone(blocks), id));
        }
    }

    /// The start of an object into a caller-supplied buffer (`buf.len() >= OBJECT_HEADER`):
    /// its flags, its full size, and how many bytes of `buf` were filled
    /// (`min(size, buf.len())`), checked for alignment, type, and bounds.
    fn object_head_into(&self, offset: u64, want: u8, buf: &mut [u8]) -> Result<(u8, u64, usize)> {
        debug_assert!(buf.len() >= OBJECT_HEADER_LEN);
        self.check(offset.is_multiple_of(8), || {
            format!("unaligned object {offset:#x}")
        })?;
        let guess = buf.len() as u64;
        let room = self.limit.get().saturating_sub(offset);
        let first = self.to_usize(guess.min(room).max(OBJECT_HEADER))?;
        self.read_into(offset, &mut buf[..first])?;
        let (kind, flags, size) = (buf[0], buf[1], le64(&buf[..first], 8));
        self.check(kind == want, || {
            format!("object {offset:#x} is type {kind}, wanted {want}")
        })?;
        self.check(size >= OBJECT_HEADER && self.within(offset, size), || {
            format!("object {offset:#x} has a bad size")
        })?;
        // An object at or near the arena's end as last read (journald
        // raises the arena, then links the object) came back short: the
        // `within` above grew the limit, so read up to what was promised.
        // Callers index the first `min(size, guess)` bytes (audit M1).
        let target = self.to_usize(size.min(guess))?;
        if target > first {
            self.read_into(offset + first as u64, &mut buf[first..target])?;
        }
        Ok((flags, size, target))
    }

    /// The start of an object: its flags, its full size and its first
    /// `min(size, guess)` bytes, from one read, checked for alignment,
    /// type and bounds.
    fn object_head(&self, offset: u64, want: u8, guess: u64) -> Result<(u8, u64, Vec<u8>)> {
        self.check(offset.is_multiple_of(8), || {
            format!("unaligned object {offset:#x}")
        })?;
        let room = self.limit.get().saturating_sub(offset);
        let mut b = self.read(offset, guess.min(room).max(OBJECT_HEADER))?;
        let (kind, flags, size) = (b[0], b[1], le64(&b, 8));
        self.check(kind == want, || {
            format!("object {offset:#x} is type {kind}, wanted {want}")
        })?;
        self.check(size >= OBJECT_HEADER && self.within(offset, size), || {
            format!("object {offset:#x} has a bad size")
        })?;
        // An object at or near the arena's end as last read (journald
        // raises the arena, then links the object) came back short: the
        // `within` above grew the limit, so read up to what was promised.
        // Callers index the first `min(size, guess)` bytes (audit M1).
        self.object_rest(offset, size.min(guess), &mut b)?;
        b.truncate(self.to_usize(size)?);
        Ok((flags, size, b))
    }

    /// The rest of an object whose head `object_head` read.
    fn object_rest(&self, offset: u64, size: u64, b: &mut Vec<u8>) -> Result<()> {
        let have = b.len() as u64;
        if size > have {
            let have_usize = b.len();
            let total = self.to_usize(size)?;
            b.resize(total, 0);
            self.read_into(offset + have, &mut b[have_usize..])?;
        }
        Ok(())
    }

    /// Refuse, from here on, an entry listing more items than an output
    /// limit of `output` bytes could ever show: each field shown spends
    /// `size_of::<Field>()` of that limit (`walk::record`), so such an
    /// entry would be left out anyway (Difference 5), and it is refused
    /// before its body is read, which bounds the memory one entry costs
    /// by the caller's limit rather than by `ENTRY_SIZE_MAX` (security
    /// audit, Task 11, M2). Unbounded until called (the tools).
    pub(crate) fn bound_entries(&self, output: usize) {
        self.output.set(output);
    }

    /// The entry at `offset`.
    ///
    /// # Errors
    ///
    /// The object isn't a well-formed entry inside the arena, or can't
    /// be read.
    pub fn entry(&self, offset: u64) -> Result<Entry> {
        self.entry_before(offset, u64::MAX)
    }

    /// An archived file's newest entry, with its offset, from the header's
    /// `tail_entry_offset`: one read where the main list's end takes one
    /// per array of its chain. `None` sends the caller to the main list: a
    /// file that isn't archived or has no entry, a header without the
    /// field (journald before 254) or with none set, and an entry that
    /// can't be read there.
    ///
    /// Why archived files alone, not `sealed`'s: journald links an entry
    /// into the main list and counts it, and only then names it here
    /// (`journal_file_link_entry`, journal-file.c v255 and v259). So the
    /// header of a live file, or of one its journald died writing
    /// (`.journal~`), can name the entry before the newest. An archived
    /// file has no such gap: `journal_file_set_offline_internal`
    /// (journal-file-util.c v255) writes `STATE_ARCHIVED` once everything
    /// before it is synced, and nothing is written after it.
    pub(crate) fn archived_tail(&self) -> Option<(u64, Entry)> {
        let h = &self.header;
        let offset = h
            .tail_entry_offset
            .filter(|&offset| h.archived() && h.n_entries > 0 && offset != 0)?;
        Some((offset, self.entry(offset).ok()?))
    }

    /// The file's newest entry as sd-journal's boot table reads it (v255
    /// and v259 sd-journal.c `journal_file_read_tail_timestamp`, the same
    /// steps in both): the entry `tail_entry_offset` names, or in a header
    /// without that field the tail object if it is an entry; failing that,
    /// in an archived file with `COMPATIBLE_TAIL_ENTRY_BOOT_ID`, the
    /// header's `tail_entry_*`; else the main list's newest entry
    /// (`journal_file_next_entry(f, 0, DIRECTION_UP)`), which `last` is,
    /// as the page read it (`walk::lasts`; `None` when the file has none
    /// or it couldn't be read, where systemd's read fails too). A tail
    /// offset of zero, or a monotonic time ahead of the realtime, is no
    /// tail (`-ENODATA`). The machine id is the header's; on 259.9 the
    /// table takes `tail_machine_id`'s where it names one.
    ///
    /// The cost: nothing when the tail is `last`, as journald 254 and
    /// later make it (`journal_file_link_entry` sets `tail_entry_offset`
    /// after linking the entry into the main list); otherwise one entry
    /// read, usually one pread. Corrupt files aside, where this reader's
    /// object checks and systemd's `check_object` don't refuse quite the
    /// same objects (as Difference 19), the result is systemd's.
    pub(crate) fn tail(&self, last: Option<&(u64, Entry)>) -> Option<Tail> {
        let h = &self.header;
        let (boot_id, monotonic, realtime) = match self.tail_source(last)? {
            TailSource::Entry(e) => (e.boot_id, e.monotonic, e.realtime),
            TailSource::Header => (
                h.tail_entry_boot_id,
                h.tail_entry_monotonic,
                h.tail_entry_realtime,
            ),
        };
        (monotonic <= realtime).then_some(Tail {
            boot_id,
            monotonic,
            realtime,
            machine_id: h.machine_id,
        })
    }

    /// Where `tail` takes its times from; `None` for no tail offset.
    fn tail_source<'a>(&self, last: Option<&'a (u64, Entry)>) -> Option<TailSource<'a>> {
        let h = &self.header;
        let offset = h.tail_entry_offset.unwrap_or(h.tail_object_offset);
        if offset == 0 {
            return None;
        }
        let read = match last {
            Some((o, e)) if *o == offset => Some(Cow::Borrowed(e)),
            // A tail object that isn't an entry is refused here, as
            // systemd checks `o->object.type == OBJECT_ENTRY`.
            _ => self.entry(offset).ok().map(Cow::Owned),
        };
        Some(match read {
            Some(e) => TailSource::Entry(e),
            None if h.compatible & COMPATIBLE_TAIL_ENTRY_BOOT_ID != 0 && h.archived() => {
                TailSource::Header
            }
            None => TailSource::Entry(Cow::Borrowed(&last?.1)),
        })
    }

    /// The machine id the entry that gave `tail` its times names, as
    /// systemd v259.9 reads it for the boot table: systemd's v259-stable
    /// commit 2d8b0b6a0aaf ("sd-journal: prefer machine ID from the tail
    /// entry", from upstream ae940730c6f2, issue #34169; first tagged in
    /// v259.9, not in v255), src/libsystemd/sd-journal/sd-journal.c
    /// `journal_file_entry_get_machine_id`, called by
    /// `journal_file_read_tail_timestamp` once the times are taken. `None`,
    /// so the header's id stays, when the times came from an archived
    /// file's header ("header-only fallback"), or the entry names no valid
    /// machine (`entry_machine_id`). For a file `tail` gave a tail; the
    /// boot table asks only for each boot's newest file
    /// (`BootOrder::name_machines`).
    ///
    /// The cost: `entry_machine_id`'s, plus the entry read again when it
    /// isn't `last` (a file whose header names another tail).
    pub(crate) fn tail_machine_id(&self, last: Option<&(u64, Entry)>) -> Option<[u8; 16]> {
        match self.tail_source(last)? {
            TailSource::Entry(e) => self.entry_machine_id(&e),
            TailSource::Header => None,
        }
    }

    /// The machine id entry `e` names, as `journal_file_entry_get_machine_id`
    /// reads it: it walks the entry's items in order and takes the first
    /// DATA object whose payload is `_MACHINE_ID=…`
    /// (`journal_file_data_payload` with the field, decompressed as far as
    /// the name); its value must be 32 characters (else `-EBADMSG`) of an
    /// id that isn't null (`id128_from_string_nonzero`). An item it can't
    /// read as a DATA object (`-EBADMSG`, `-EADDRNOTAVAIL`) is passed over;
    /// any other error ends the walk. `None` when no item names a machine,
    /// the first that does is invalid, or a read failed otherwise: here a
    /// read the system refused (`Io`), and every other error is
    /// corruption, passed over.
    ///
    /// One pread per item read, up to the `_MACHINE_ID=` one (every item
    /// when there is none). journald adds `_MACHINE_ID=` to every entry,
    /// and its DATA object comes early in each file, so on journald's
    /// files that is the first few items (they are in offset order).
    /// journal-remote keeps a source's fields as sent.
    ///
    /// Why not the `_MACHINE_ID` FIELD object's list of values
    /// (`field_values`): a constant three preads where this is usually
    /// fewer, but a list cut by corruption elsewhere in it would lose the
    /// tail's value, and systemd reads the entry's items.
    ///
    /// Two departures, neither on files as journald writes them:
    /// - A compressed object that would decode past the field's 44 bytes
    ///   is passed over undecoded, where systemd stops at it with the
    ///   header's id if its name is `_MACHINE_ID`: it differs only for an
    ///   entry with a malformed compressed `_MACHINE_ID=` before another.
    ///   journald stores a payload compressed only when that makes it
    ///   shorter (`maybe_compress_payload`), so a 44-byte `_MACHINE_ID=`
    ///   is never stored compressed longer, and no valid one is missed.
    /// - A file cut short after it was opened: the read past its new end
    ///   is `Io` here and ends the walk, where systemd's fstat in
    ///   `journal_file_move_to` sees the cut, returns `-EADDRNOTAVAIL` and
    ///   passes the item over. The next page opens the file again.
    fn entry_machine_id(&self, e: &Entry) -> Option<[u8; 16]> {
        for &item in &e.items {
            match self.machine_id_item(item) {
                Ok(MachineItem::Named(id)) => return id,
                Err(err) if err.is_io() => return None,
                // Another field, or corruption: passed over.
                Ok(MachineItem::Other) | Err(_) => {}
            }
        }
        None
    }

    /// What the DATA object at `offset` says of the machine, read from
    /// its first bytes in one pread.
    fn machine_id_item(&self, offset: u64) -> Result<MachineItem> {
        let start = self.data_header();
        let start_usize = self.to_usize(start)?;
        let field = MACHINE_ID_FIELD.len();
        let want = start_usize + MACHINE_ID_PAYLOAD;
        // Max `want` is `DATA_HEADER_COMPACT (72) + MACHINE_ID_PAYLOAD (44) = 116`.
        let mut stack = [0u8; DATA_HEADER_COMPACT_LEN + MACHINE_ID_PAYLOAD];
        let (flags, size, filled) =
            self.object_head_into(offset, OBJECT_DATA, &mut stack[..want])?;
        self.check(size >= start, || {
            format!("data object {offset:#x} has a bad size")
        })?;
        // The payload's first bytes, all of it when it is no longer than a
        // machine id's field: `object_head_into` reads them, in its one pread,
        // or in a second one for an object past the arena as last read
        // (the file grew since).
        let stored = &stack[start_usize..filled];
        let stored_len = size - start;
        let decompressed: Vec<u8>;
        let (payload, len): (&[u8], u64) =
            if flags & (COMPRESSED_XZ | COMPRESSED_LZ4 | COMPRESSED_ZSTD) == 0 {
                (stored, stored_len)
            } else if stored_len > MACHINE_ID_PAYLOAD as u64 {
                return Ok(MachineItem::Other);
            } else {
                match decompress_compressed(flags, stored, MACHINE_ID_PAYLOAD, &mut 0, None) {
                    Ok(p) => {
                        let len = p.len() as u64;
                        decompressed = p;
                        (&decompressed, len)
                    }
                    Err(ReadErrorKind::OverLimit { .. }) => return Ok(MachineItem::Other),
                    Err(k) => return Err(self.error(in_context(&format!("data {offset:#x}"), k))),
                }
            };
        if !payload.starts_with(MACHINE_ID_FIELD) {
            return Ok(MachineItem::Other);
        }
        let value = (len == MACHINE_ID_PAYLOAD as u64).then_some(&payload[field..]);
        Ok(MachineItem::Named(
            value.and_then(crate::MachineId::from_hex),
        ))
    }

    /// An entry that must end by `end`: the next newer entry's offset,
    /// since journald appends objects and they never overlap. Checked
    /// before the rest of its body is read, so a corrupt size can't make
    /// many entries each read the rest of the file. Most entries fit
    /// `READ_GUESS`, so this is one `pread`, rarely two.
    ///
    /// # Errors
    ///
    /// As `entry`, and an entry running past `end`.
    pub fn entry_before(&self, offset: u64, end: u64) -> Result<Entry> {
        let mut stack = [0u8; READ_GUESS_LEN];
        let (_, size, filled) = self.object_head_into(offset, OBJECT_ENTRY, &mut stack)?;
        let item = if self.header.compact() { 4 } else { 16 };
        // At least one whole item, as sd-journal's check_object requires.
        self.check(
            size > ENTRY_HEADER
                && size <= ENTRY_SIZE_MAX
                && (size - ENTRY_HEADER).is_multiple_of(item),
            || format!("entry {offset:#x} has a bad size"),
        )?;
        self.check(offset + size <= end, || {
            format!("entry {offset:#x} overlaps the next entry")
        })?;
        let n = (size - ENTRY_HEADER) / item;
        let output = self.output.get();
        if n > (output / std::mem::size_of::<crate::Field>()) as u64 {
            return Err(self.error(ReadErrorKind::OverLimit {
                context: format!("entry {offset:#x} lists {n} items, more than the limit can show"),
                over: OverLimit { limit: output },
            }));
        }
        let heap: Vec<u8>;
        let b: &[u8] = if size <= READ_GUESS {
            &stack[..filled]
        } else {
            let total = self.to_usize(size)?;
            let mut v = vec![0u8; total];
            v[..filled].copy_from_slice(&stack[..filled]);
            self.read_into(offset + filled as u64, &mut v[filled..])?;
            heap = v;
            &heap
        };
        self.check(le64(b, 16) != 0, || {
            format!("entry {offset:#x} has no sequence number")
        })?;
        let n = self.to_usize(n)?;
        let step = self.to_usize(item)?;
        let mut items = Vec::with_capacity(n);
        for i in 0..n {
            let at = 64 + i * step;
            items.push(if self.header.compact() {
                u64::from(le32(b, at))
            } else {
                le64(b, at)
            });
        }
        Ok(Entry {
            seqnum: le64(b, 16),
            realtime: le64(b, 24),
            monotonic: le64(b, 32),
            boot_id: id(b, 40),
            xor_hash: le64(b, 56),
            items,
        })
    }

    fn data_header(&self) -> u64 {
        if self.header.compact() {
            DATA_HEADER_COMPACT
        } else {
            DATA_HEADER
        }
    }

    /// A DATA object's payload (`FIELD=value`), decompressed. For the
    /// tools and tests only (`testing`): the library reads payloads
    /// within its output limit.
    ///
    /// # Errors
    ///
    /// The object isn't a well-formed DATA object inside the arena, its
    /// payload doesn't decode, or it holds more than `DATA_SIZE_MAX`.
    #[cfg(any(test, feature = "testing"))]
    pub fn data_payload(&self, offset: u64) -> Result<Vec<u8>> {
        self.payload(offset, DATA_SIZE_MAX, &mut 0, None)
    }

    /// A DATA object's payload, refused with `OverLimit` when it holds
    /// more than `max` bytes (at most `DATA_SIZE_MAX`).
    ///
    /// # Errors
    ///
    /// As `data_payload`, and `ReadErrorKind::OverLimit` over `max`.
    pub fn data_payload_within(&self, offset: u64, max: usize) -> Result<Vec<u8>> {
        self.payload(offset, max, &mut 0, None)
    }

    /// A DATA object's payload within `left` bytes, which it spends: the
    /// whole object and what it decoded, whether it succeeds or fails (a
    /// corrupt stream can decode a long way before it fails). The query's
    /// `decode` bounds its work this way.
    ///
    /// # Errors
    ///
    /// As `data_payload`, and `ReadErrorKind::OverLimit` when it spent
    /// more than was left.
    #[cfg(any(test, feature = "testing"))]
    pub fn data_payload_spending(&self, offset: u64, left: &mut usize) -> Result<Vec<u8>> {
        self.data_payload_spending_inner(offset, left, None)
    }

    /// As `data_payload_spending`, reusing `scratch`'s zstd decoder and
    /// chunk buffer across objects.
    pub(crate) fn data_payload_spending_with(
        &self,
        offset: u64,
        left: &mut usize,
        scratch: &mut DecompressScratch,
    ) -> Result<Vec<u8>> {
        self.data_payload_spending_inner(offset, left, Some(scratch))
    }

    fn data_payload_spending_inner(
        &self,
        offset: u64,
        left: &mut usize,
        scratch: Option<&mut DecompressScratch>,
    ) -> Result<Vec<u8>> {
        let mut cost = 0;
        let allowed = *left;
        let out = self.payload(offset, allowed, &mut cost, scratch);
        let over = cost > allowed;
        *left = allowed.saturating_sub(cost);
        match out {
            // A failed read is reported as what it is, corruption, even
            // when it also spent what was left.
            Err(e) => Err(e),
            // Read, but its header made it spend more than was left: over.
            Ok(_) if over => Err(self.error(ReadErrorKind::OverLimit {
                context: format!("data {offset:#x}"),
                over: OverLimit { limit: allowed },
            })),
            ok => ok,
        }
    }

    fn payload(
        &self,
        offset: u64,
        max: usize,
        cost: &mut usize,
        scratch: Option<&mut DecompressScratch>,
    ) -> Result<Vec<u8>> {
        let max = max.min(DATA_SIZE_MAX);
        let start = self.data_header();
        // Most objects fit this read, on the stack: their payload is the
        // one allocation.
        let mut head = [0u8; READ_GUESS_LEN];
        let (flags, size, filled) = self.object_head_into(offset, OBJECT_DATA, &mut head)?;
        self.check(
            size >= start && size - start <= DATA_SIZE_MAX as u64,
            || format!("data object {offset:#x} has a bad size"),
        )?;
        // Refused before reading the rest: stored as written, it is too
        // long; and journald stores a payload compressed only when that
        // makes it shorter (maybe_compress_payload compresses into
        // size - 1 bytes, journal-file.c v255), so compressed it decodes
        // to more still.
        if size - start > max as u64 {
            return Err(self.error(ReadErrorKind::OverLimit {
                context: format!("data {offset:#x}"),
                over: OverLimit { limit: max },
            }));
        }
        // Every attempt spends the whole object, header included, so many
        // empty or failing reads still add up.
        let size = self.to_usize(size)?;
        *cost += size;
        let start = self.to_usize(start)?;
        let compressed = flags & (COMPRESSED_XZ | COMPRESSED_LZ4 | COMPRESSED_ZSTD) != 0;
        let whole: Vec<u8>;
        let stored = if filled == size {
            &head[start..size]
        } else {
            // The payload past the header alone, the first read's part
            // copied, the rest read after it.
            let mut payload = vec![0u8; size - start];
            let (first, rest) = payload.split_at_mut(filled - start);
            first.copy_from_slice(&head[start..filled]);
            self.read_into(offset + filled as u64, rest)?;
            if !compressed {
                return Ok(payload);
            }
            whole = payload;
            &whole
        };
        if !compressed {
            return Ok(stored.to_vec());
        }
        decompress_compressed(flags, stored, max, cost, scratch)
            .map_err(|k| self.error(in_context(&format!("data {offset:#x}"), k)))
    }

    /// A DATA object's entry list, stored hash and next link in its hash
    /// chain, checked to lie past the object's end (`forward`).
    fn data_ref(&self, offset: u64) -> Result<(DataRef, u64, u64)> {
        let mut b = [0u8; DATA_HEADER_LEN];
        let (_, size, _) = self.object_head_into(offset, OBJECT_DATA, &mut b)?;
        self.check(size >= self.data_header(), || "short data object".into())?;
        Ok((
            DataRef {
                offset,
                entry_offset: le64(&b, 40),
                entry_array_offset: le64(&b, 48),
                n_entries: le64(&b, 56),
            },
            le64(&b, 16),                                     // hash
            forward(&self.path, offset, size, le64(&b, 24))?, // next_hash_offset
        ))
    }

    /// The number of hash-table buckets, with the table checked as
    /// sd-journal checks it on open (journal-file.c, `hash_table_is_valid`):
    /// whole items, inside the arena, and no offset without a size or the
    /// reverse. sd-journal refuses the whole file; this refuses lookups
    /// only, so the entries are still read in file order (journal spec,
    /// Difference 9).
    fn buckets(&self) -> Result<u64> {
        self.table_buckets(
            "data",
            self.header.data_hash_table_offset,
            self.header.data_hash_table_size,
        )
    }

    /// The buckets of the `what` hash table at `offset`, `size` bytes,
    /// checked as `buckets` describes; 0 for no table.
    fn table_buckets(&self, what: &str, offset: u64, size: u64) -> Result<u64> {
        if offset == 0 && size == 0 {
            return Ok(0);
        }
        self.check(
            size > 0
                && size.is_multiple_of(16)
                && offset >= self.header.size + OBJECT_HEADER
                && self.within(offset, size),
            || format!("bad {what} hash table ({size} bytes at {offset:#x})"),
        )?;
        Ok(size / 16)
    }

    /// The head of hash-table bucket `b` (< `buckets()`, so in the table).
    fn bucket_head(&self, b: u64) -> Result<u64> {
        let mut item = [0u8; 16];
        self.read_into(self.header.data_hash_table_offset + b * 16, &mut item)?;
        Ok(le64(&item, 0))
    }

    /// The hash of `payload` as this file's DATA objects store it.
    #[must_use]
    pub fn hash(&self, payload: &[u8]) -> u64 {
        if self.header.keyed() {
            hash::keyed(&self.header.file_id, payload)
        } else {
            hash::jenkins64(payload)
        }
    }

    /// Find the DATA object for `FIELD=value` through the data hash table
    /// ("Hash Table Objects"): the bucket's chain, comparing hash then
    /// payload. `None` when no entry in this file carries it.
    ///
    /// # Errors
    ///
    /// A bad hash table, a chain that can't be followed, or a candidate
    /// that can't be read.
    pub fn find_data(&self, payload: &[u8]) -> Result<Option<DataRef>> {
        let buckets = self.buckets()?;
        if buckets == 0 {
            return Ok(None);
        }
        let h = self.hash(payload);
        let mut at = self.bucket_head(h % buckets)?;
        while at != 0 {
            let (d, stored, next) = self.data_ref(at)?;
            if stored == h {
                // Decoded only as far as the value looked for: a chain of
                // objects claiming its hash can't each cost a full
                // decompression.
                match self.data_payload_within(at, payload.len()) {
                    Ok(p) if p == payload => return Ok(Some(d)),
                    Err(e) if !e.is_over_limit() => {
                        return Err(e);
                    }
                    _ => {}
                }
            }
            at = next;
        }
        Ok(None)
    }

    /// The DATA objects of `field`'s values (`FIELD=value`, each with its
    /// payload), newest first, as sd-journal enumerates them
    /// (src/libsystemd/sd-journal/sd-journal.c v259,
    /// `sd_journal_enumerate_unique`): the FIELD object found through the
    /// field hash table (journal-file.c
    /// `journal_file_find_field_object_with_hash`: the bucket's chain,
    /// comparing hash, size and name), then its `head_data_offset` and each
    /// DATA object's `next_field_offset`. journald prepends a new value
    /// (`journal_file_link_data`), so each link must point to a lower
    /// offset; one that doesn't would loop, and is corrupt. Empty when the
    /// file has no field table or no such field. A value whose payload is
    /// over `max` bytes is left out: the caller looks for none so long.
    /// One pread for the bucket, one per FIELD object in its chain, one per
    /// value (its payload read with it unless compressed or larger than
    /// the read). At most [`FIELD_VALUES_MAX`] values are walked.
    ///
    /// # Errors
    ///
    /// A bad field table, a link that can't be followed, an object that
    /// can't be read, or more values than the bound.
    pub(crate) fn field_values(&self, field: &[u8], max: usize) -> Result<Vec<(DataRef, Vec<u8>)>> {
        self.field_values_within(field, max, FIELD_VALUES_MAX)
    }

    /// [`Self::field_values`], walking at most `values` values.
    pub(crate) fn field_values_within(
        &self,
        field: &[u8],
        max: usize,
        values: usize,
    ) -> Result<Vec<(DataRef, Vec<u8>)>> {
        let offset = self.header.field_hash_table_offset;
        let buckets = self.table_buckets("field", offset, self.header.field_hash_table_size)?;
        if buckets == 0 {
            return Ok(Vec::new());
        }
        let h = self.hash(field);
        let mut bucket = [0u8; 16];
        self.read_into(offset + h % buckets * 16, &mut bucket)?;
        let mut link = le64(&bucket, 0);
        let mut head = 0;
        while link != 0 {
            let (_, osize, mut b) = self.object_head(link, OBJECT_FIELD, READ_GUESS)?;
            self.check(osize >= 40, || format!("field object {link:#x} is short"))?;
            if le64(&b, 16) == h && osize == 40 + field.len() as u64 {
                self.object_rest(link, osize, &mut b)?;
                if &b[40..] == field {
                    head = le64(&b, 32);
                    break;
                }
            }
            link = forward(&self.path, link, osize, le64(&b, 24))?;
        }
        let mut out = Vec::new();
        let start = self.data_header();
        let mut walked = 0;
        while head != 0 {
            walked += 1;
            self.check(walked <= values, || {
                format!(
                    "field {} has more than {values} values",
                    String::from_utf8_lossy(field)
                )
            })?;
            let (flags, osize, b) = self.object_head(head, OBJECT_DATA, READ_GUESS)?;
            self.check(osize >= start, || "short data object".into())?;
            let d = DataRef {
                offset: head,
                entry_offset: le64(&b, 40),
                entry_array_offset: le64(&b, 48),
                n_entries: le64(&b, 56),
            };
            let payload = if flags == 0 && b.len() as u64 == osize {
                Some(b[self.to_usize(start)?..].to_vec()).filter(|p| p.len() <= max)
            } else {
                match self.data_payload_within(head, max) {
                    Ok(p) => Some(p),
                    Err(e) if e.is_over_limit() => None,
                    Err(e) => return Err(e),
                }
            };
            if let Some(p) = payload {
                out.push((d, p));
            }
            let next = le64(&b, 32);
            self.check(next < head, || {
                format!("field list link {head:#x} -> {next:#x} doesn't point back")
            })?;
            head = next;
        }
        Ok(out)
    }

    /// Every DATA object reachable from the hash table, with its stored
    /// hash: for checking our hash functions against journald's (the
    /// hash-check tool and tests only, under `testing`). Each
    /// object must sit in its hash's bucket, as journald links it
    /// (`journal_file_link_data`: `hash % buckets`); that also means no two
    /// buckets share a chain, so the walk reads each object once.
    ///
    /// # Errors
    ///
    /// As `find_data`, and an object in another bucket than its hash's.
    #[cfg(any(test, feature = "testing"))]
    pub fn all_data(&self) -> Result<Vec<(u64, u64)>> {
        let buckets = self.buckets()?;
        let mut out = Vec::new();
        for b in 0..buckets {
            let mut at = self.bucket_head(b)?;
            while at != 0 {
                let (_, stored, next) = self.data_ref(at)?;
                self.check(stored % buckets == b, || {
                    format!("data object {at:#x} is in hash bucket {b}, not its own")
                })?;
                out.push((at, stored));
                at = next;
            }
        }
        Ok(out)
    }
}

// The entry lists: the file's own (every entry, in file order) and each
// DATA object's ("Entry Array Objects").
impl JournalFile {
    /// Entry offsets of the whole file, in file order; an error if any
    /// part of the chain can't be read. For the tools and tests only
    /// (`testing`): the library walks newest first.
    ///
    /// # Errors
    ///
    /// The first error the walk met (see `EntriesRev`).
    #[cfg(any(test, feature = "testing"))]
    pub fn all_entries(&self) -> Result<Vec<u64>> {
        let mut out = self.all_entries_rev().collect::<Result<Vec<u64>>>()?;
        out.reverse();
        Ok(out)
    }

    /// Entry offsets of the whole file, newest first, read lazily.
    #[must_use]
    pub fn all_entries_rev(&self) -> EntriesRev<'_> {
        EntriesRev::new(
            self,
            self.header.entry_array_offset,
            self.header.n_entries,
            None,
        )
    }

    /// Entry offsets referencing a DATA object, newest first, read lazily:
    /// the chain of entry arrays, then the in-line first entry.
    #[must_use]
    pub fn entries_of_rev(&self, d: &DataRef) -> EntriesRev<'_> {
        // journald sets the in-line entry before it counts it
        // (link_entry_into_array_plus_one): an offset with no count yet is
        // a live file caught mid-link, nothing to read; a count with no
        // offset is corruption (sd-journal's check_object).
        if d.n_entries == 0 {
            return EntriesRev::new(self, 0, 0, None);
        }
        if d.entry_offset == 0 {
            let mut empty = EntriesRev::new(self, 0, 0, None);
            empty.first.push(self.error(ReadErrorKind::Corrupt(format!(
                "data {:#x} has a bad entry count",
                d.offset
            ))));
            return empty;
        }
        EntriesRev::new(
            self,
            d.entry_array_offset,
            d.n_entries - 1,
            Some(d.entry_offset),
        )
    }

    fn array_item_size(&self) -> u64 {
        if self.header.compact() { 4 } else { 8 }
    }

    /// Whether an entry-array item `off` can be an entry's offset:
    /// aligned, past the header, inside the arena (so never 0).
    #[must_use]
    pub fn plausible_entry(&self, off: u64) -> bool {
        // `within` re-stats: an entry appended since the open is in the
        // arena.
        off.is_multiple_of(8) && self.within(off, ENTRY_HEADER)
    }

    /// An entry array's size and next link, from one read of its first 24
    /// bytes.
    fn array_head(&self, at: u64) -> Result<(u64, u64)> {
        let mut b = [0u8; ENTRY_ARRAY_HEADER_LEN];
        let (_, size, _) = self.object_head_into(at, OBJECT_ENTRY_ARRAY, &mut b)?;
        self.check(size >= ENTRY_ARRAY_HEADER, || "short entry array".into())?;
        Ok((size, le64(&b, 16)))
    }
}

/// An entry array's items, as read: 4 bytes each in a compact file, 8
/// otherwise (journal-def.h `EntryArrayObject`).
fn array_items(b: &[u8], compact: bool) -> impl Iterator<Item = u64> + '_ {
    let (width, read): (usize, fn(&[u8]) -> u64) = if compact {
        (4, |c| u64::from(le32(c, 0)))
    } else {
        (8, |c| le64(c, 0))
    };
    b.chunks_exact(width).map(read)
}

/// Items read per `pread` when walking a chain backwards: 4 KiB of regular
/// items. The arrays double in size, so the newest few hundred entries sit
/// in the last one or two arrays and one read usually covers a page. A
/// follow's forward read (`entries_since`) takes at most this many too.
const CHUNK_ITEMS_LEN: usize = 512;
const CHUNK_ITEMS: u64 = CHUNK_ITEMS_LEN as u64;

/// An entry-array chain ("Entry Array Objects") walked from its end,
/// newest first, reading only what is asked for.
///
/// Building it reads each array's 24-byte head to learn the chain's
/// shape: an array's capacity, and the `n` links (from the file; capped by
/// the most entries the arena could hold) spread over them. Items are then
/// read in chunks from the last array backwards. journald only appends, so
/// arrays link forward, past their own end (`forward`, which rules out a
/// cycle), and their items never decrease; a decrease is corruption.
///
/// Corruption costs only what it hides, as sd-journal's `generic_array_get`
/// has it: a chain that can't be followed ends there, and the arrays
/// before the break are still walked; an array whose items go out of
/// order, or can't be read, is left at that point and the walk goes on
/// with the older arrays (going up, sd-journal "moves back to the previous
/// entry array"). Each error is yielded where it was met: a chain cut
/// short first (the entries past the break are the newest), an array left
/// at its gap, so a caller that stops after N entries still sees it. An
/// item that can't be an entry's offset is refused and skipped.
///
/// - A repeat is skipped, as sd-journal skips it: systemd 237 and 245
///   link an entry once per item, and an entry carrying the same
///   FIELD=value twice lists its offset twice in a row (so does the v249
///   tag; 22.04's 249.11 drops duplicate items, as 255 does). It
///   still counts against `n`, as systemd's `n_entries` rose once per link;
///   reading past `n` would reach slots written after it was read.
/// - A zero item (a slot never written, as after an unclean shutdown) is
///   skipped (journal spec, Difference 8): our choice, not parity.
///   sd-journal depends on the path: its unfiltered walk skips a bad item
///   (`generic_array_get`), while its match path bisects
///   (`generic_array_bisect`) and cuts the array short at a zero, or with
///   v249's chain cache drops the file. UNVERIFIED against a real file
///   with one.
/// - A stale item naming a real older entry looks out of order: its array
///   is left there, reported (Difference 10). The stale item itself comes
///   out before the break is seen (it is lower than the item after it), so
///   the walk's own check of each entry (`entry_before`, Task 3) is what
///   keeps it from being shown wrong.
#[derive(Debug)]
pub struct EntriesRev<'a> {
    f: &'a JournalFile,
    /// (array offset, items not yet read) per array, oldest first; the
    /// last one is being read.
    arrays: Vec<(u64, u64)>,
    /// Items read but not yet returned, in file order (popped from the end).
    buf: Vec<u64>,
    /// A DATA object's in-line first entry, returned last.
    inline: Option<u64>,
    last: Option<u64>,
    /// Errors met building the chain: they stand for the arrays past a
    /// break, newer than every entry reachable, so they come first.
    first: Vec<ReadError>,
}

impl<'a> EntriesRev<'a> {
    fn new(f: &'a JournalFile, mut at: u64, n: u64, inline: Option<u64>) -> Self {
        let item = f.array_item_size();
        let n = n.min((f.limit.get() - f.header.size) / ENTRY_HEADER);
        let mut arrays = Vec::new();
        let mut first = Vec::new();
        let mut links = 0u64;
        while at != 0 && links < n {
            let (size, next) = match f.array_head(at) {
                Ok(head) => head,
                Err(e) => {
                    first.push(e);
                    break;
                }
            };
            let count = ((size - ENTRY_ARRAY_HEADER) / item).min(n - links);
            arrays.push((at, count));
            links += count;
            // A bad link ends the chain here; this array is still read.
            match forward(&f.path, at, size, next) {
                Ok(next) => at = next,
                Err(e) => {
                    first.push(e);
                    break;
                }
            }
        }
        Self {
            f,
            arrays,
            buf: Vec::new(),
            inline,
            last: None,
            first,
        }
    }

    fn corrupt(&self, what: String) -> ReadError {
        self.f.error(ReadErrorKind::Corrupt(what))
    }

    /// The index in the chain (its items counted from its head, zero
    /// slots and repeats included, as `entries_since` counts them) of the
    /// offset `next` gave last; for the main list, the number of entries
    /// before it. A follow starting from a page's end goes on after it
    /// (`Follow::start`). Only meaningful right after `next` gave an
    /// offset from the chain, not the in-line entry.
    pub(crate) fn index(&self) -> u64 {
        // The arrays older than the one being read are unread, so each
        // still counts its whole length; this one has `left` items below
        // its buffer, whose top item was just popped.
        self.arrays.split_last().map_or(0, |((_, left), older)| {
            older.iter().map(|a| a.1).sum::<u64>() + left + self.buf.len() as u64
        })
    }

    /// Drop the items not yet returned for which `newer` holds, found by
    /// a bisect over them: in a file journald wrote, a list's items rise
    /// with their entries' sequence numbers, so the items a walk back
    /// would skip one by one are the list's newest end. `newer` says of an
    /// entry offset whether it is past the walk's cursor, `None` when its
    /// entry can't be read. `false`, with nothing changed, when an item
    /// can't be read, is 0 or isn't an entry offset, or `newer` can't
    /// tell: the walk then goes on an entry at a time, as without this.
    /// `index` stays the list's index of the next item returned.
    ///
    /// It follows sd-journal's seek to a cursor in a file of the cursor's
    /// seqnum id, by sequence number (sd-journal.c
    /// `find_location_for_match`). Why not this module's
    /// `JournalFile::bisect`, which emulates journal-file.c's
    /// `generic_array_bisect` for the forward pages: that one walks the
    /// chain from its head and keeps systemd's quirks for parity (its
    /// chain cache, an array cut short at a zero or unreadable item and
    /// the bisect going on), where this one bisects only what the walk
    /// hasn't read, the arrays' heads already read and the read buffer
    /// included, and gives up on anything odd, so the walk reads on as
    /// before. Why not std's `partition_point`: it can't fail, and knows
    /// nothing of chained arrays read lazily.
    pub(crate) fn seek_below(&mut self, newer: &mut dyn FnMut(u64) -> Option<bool>) -> bool {
        let lefts: u64 = self.arrays.iter().map(|a| a.1).sum();
        let total = lefts + self.buf.len() as u64;
        // Items before `lo` aren't newer; items from `hi` on are.
        let (mut lo, mut hi) = (0u64, total);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let off = if mid >= lefts {
                let Some(off) = usize::try_from(mid - lefts)
                    .ok()
                    .and_then(|i| self.buf.get(i))
                else {
                    return false;
                };
                *off
            } else {
                let mut i = mid;
                let mut found = None;
                for (at, left) in &self.arrays {
                    if i < *left {
                        found = Some(*at);
                        break;
                    }
                    i -= *left;
                }
                let Some(at) = found else {
                    return false;
                };
                match self.f.array_item(at, i) {
                    Ok(off) => off,
                    Err(_) => return false,
                }
            };
            if off == 0 || !self.f.plausible_entry(off) {
                return false;
            }
            match newer(off) {
                Some(true) => hi = mid,
                Some(false) => lo = mid + 1,
                None => return false,
            }
        }
        if lo >= lefts {
            let keep = usize::try_from(lo - lefts).unwrap_or(usize::MAX);
            self.buf.truncate(keep);
            return true;
        }
        self.buf.clear();
        let mut left_over = lo;
        let mut kept = 0;
        for (i, (_, left)) in self.arrays.iter_mut().enumerate() {
            if left_over < *left {
                *left = left_over;
                kept = i + 1;
                break;
            }
            left_over -= *left;
            kept = i + 1;
        }
        self.arrays.truncate(kept);
        true
    }

    /// The next older offset, an error where one was met, or `None` at
    /// the end.
    fn advance(&mut self) -> Option<Result<u64>> {
        if !self.first.is_empty() {
            return Some(Err(self.first.remove(0)));
        }
        let item = self.f.array_item_size();
        loop {
            if let Some(off) = self.buf.pop() {
                if off == 0 {
                    continue;
                }
                // `plausible_entry`: one that can't be an entry is refused
                // before it becomes the order check's reference, so a
                // bogus low item can't make every older item look out of
                // order.
                if !self.f.plausible_entry(off) {
                    let at = self.arrays.last().map_or(0, |a| a.0);
                    return Some(Err(self.corrupt(format!(
                        "entry array {at:#x} lists {off:#x}, not an entry offset"
                    ))));
                }
                match self.last {
                    Some(last) if off == last => continue,
                    Some(last) if off > last => {
                        // Out of order: leave this array here, and start
                        // the older one afresh (the walk's own checks,
                        // `entry_before`, catch an entry out of place).
                        let at = self.arrays.last().map_or(0, |a| a.0);
                        self.buf.clear();
                        self.arrays.pop();
                        self.last = None;
                        return Some(Err(
                            self.corrupt(format!("entry array {at:#x} is out of order"))
                        ));
                    }
                    _ => {}
                }
                self.last = Some(off);
                return Some(Ok(off));
            }
            let Some((at, left)) = self.arrays.last_mut() else {
                // The in-line entry may repeat as the chain's first item on
                // systemd 249 (see above).
                // It is the oldest: one newer than the chain is corruption.
                let inline = self.inline.take()?;
                if let Some(last) = self.last
                    && inline > last
                {
                    return Some(Err(self.corrupt(format!(
                        "in-line entry {inline:#x} is newer than its entry array chain"
                    ))));
                }
                if Some(inline) == self.last {
                    return None;
                }
                return Some(Ok(inline));
            };
            if *left == 0 {
                self.arrays.pop();
                continue;
            }
            let k = (*left).min(CHUNK_ITEMS);
            let lo = *left - k;
            let at = *at;
            *left = lo;
            let mut chunk = [0u8; CHUNK_ITEMS_LEN * 8];
            let byte_len = match self.f.to_usize(k * item) {
                Ok(n) => n,
                Err(e) => {
                    self.arrays.pop();
                    return Some(Err(e));
                }
            };
            match self
                .f
                .read_into(at + ENTRY_ARRAY_HEADER + lo * item, &mut chunk[..byte_len])
            {
                Ok(()) => {
                    self.buf.clear();
                    self.buf
                        .extend(array_items(&chunk[..byte_len], self.f.header.compact()));
                }
                Err(e) => {
                    self.arrays.pop();
                    return Some(Err(e));
                }
            }
        }
    }
}

impl Iterator for EntriesRev<'_> {
    type Item = Result<u64>;

    /// The next older entry offset, or an error in the place it was met:
    /// first for a chain cut short (its newest arrays are missing), at the
    /// gap for an array left. The walk goes on after an error.
    fn next(&mut self) -> Option<Result<u64>> {
        self.advance()
    }
}

/// One entry list as sd-journal bisects it: a DATA object's (its in-line
/// first entry, the "extra", then its chain of entry arrays) or the file's
/// main entry array chain (no extra). Indexes count the extra as 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EntryList {
    extra: Option<u64>,
    /// The chain's first entry array; 0 for none.
    first: u64,
    /// The items in the chain (the extra not counted).
    n: u64,
}

impl EntryList {
    /// A DATA object's entry list. Its `n_entries` counts the extra
    /// (`generic_array_bisect_for_data`).
    pub(crate) fn of_data(d: &DataRef) -> Self {
        if d.n_entries == 0 {
            return Self {
                extra: None,
                first: 0,
                n: 0,
            };
        }
        Self {
            extra: Some(d.entry_offset),
            first: d.entry_array_offset,
            n: d.n_entries - 1,
        }
    }
}

/// What a bisect compares an entry by: journal-file.c's `test_object_offset`,
/// `_seqnum`, `_monotonic` and `_realtime` (systemd v259).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Offset,
    Seqnum,
    Monotonic,
    Realtime,
}

/// journal-file.c's chain cache (v259 `ChainCacheItem`, `chain_cache_put`):
/// per chain, where its last bisect ended, so the next bisect of that chain
/// can start there. A page starts with none, as journalctl's run does for
/// a file whose header names its tail entry (systemd 254 and later write
/// `tail_entry_offset`); for an older file, journalctl's first read of the
/// tail (`journal_file_read_tail_timestamp`) can fill the main chain's
/// entry, which only a query matching every entry bisects (none of sb's
/// does). At most `CHAIN_CACHE_MAX` (20) chains, the first put given up
/// first, and a lookup doesn't reorder (an `OrderedHashmap` and
/// `ordered_hashmap_steal_first`). Why not the `lru` crate, in the tree: it
/// promotes an entry on use, which would give up other chains than
/// systemd does.
#[derive(Debug, Default)]
pub(crate) struct ChainCache {
    items: Vec<ChainItem>,
}

#[derive(Debug, Clone, Copy)]
struct ChainItem {
    /// The chain's first array: the key.
    first: u64,
    /// The array the bisect ended in.
    array: u64,
    /// That array's first item.
    begin: u64,
    /// The items in the arrays before it.
    total: u64,
    /// The index the bisect ended at, in that array.
    last_index: u64,
}

/// `CHAIN_CACHE_MAX` (journal-file.c).
const CHAIN_CACHE_MAX: usize = 20;

impl ChainCache {
    fn get(&self, first: u64) -> Option<ChainItem> {
        self.items.iter().find(|c| c.first == first).copied()
    }

    /// `chain_cache_put`: a chain whose bisect ended in its first array
    /// isn't worth caching, unless it already is.
    fn put(&mut self, item: ChainItem) {
        if let Some(c) = self.items.iter_mut().find(|c| c.first == item.first) {
            *c = item;
            return;
        }
        if item.array == item.first {
            return;
        }
        if self.items.len() >= CHAIN_CACHE_MAX {
            self.items.remove(0);
        }
        self.items.push(item);
    }
}

/// What a bisect met on its way: the entries it couldn't read (systemd
/// only logs them), and whether it cut an array short at a bad item, a zero
/// slot included (then "nothing found" may only mean "nothing before it").
#[derive(Debug, Default)]
pub(crate) struct Met {
    pub(crate) errors: Vec<ReadError>,
    pub(crate) cut: bool,
}

/// A bisect's result: the entry's offset, and its index in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) offset: u64,
    pub(crate) index: u64,
}

/// A bisect step's test of one item (`TEST_LEFT`, `TEST_RIGHT`, `TEST_FOUND`),
/// or an item that isn't a readable entry (`-EBADMSG`, `-EADDRNOTAVAIL`).
enum Test {
    Left,
    Right,
    Found,
    Invalid(ReadError),
}

/// `generic_array_bisect_step`'s outcome going down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stepped {
    Left,
    Right,
    /// `TEST_GOTO_PREVIOUS`: going down, nothing is found.
    Previous,
    /// `TEST_GOTO_NEXT`: on to the next array.
    Next,
}

/// What a bisect looks for: the first entry whose `key` is at or after
/// `needle` (`DIRECTION_DOWN`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Probe {
    pub(crate) key: Key,
    pub(crate) needle: u64,
}

/// The state of one array's bisect: the array, and `m`, `left` and `right`
/// in `generic_array_bisect`.
struct Bounds {
    array: u64,
    m: u64,
    left: u64,
    right: u64,
}

impl JournalFile {
    /// The file's main entry array chain, as a bisect reads it.
    pub(crate) fn main_list(&self) -> EntryList {
        EntryList {
            extra: None,
            first: self.header.entry_array_offset,
            n: self.header.n_entries,
        }
    }

    /// The item `i` of the entry array at `array`.
    fn array_item(&self, array: u64, i: u64) -> Result<u64> {
        let width = self.array_item_size();
        let mut b = [0u8; 8];
        let len = self.to_usize(width)?;
        self.read_into(array + ENTRY_ARRAY_HEADER + i * width, &mut b[..len])?;
        Ok(if self.header.compact() {
            u64::from(le32(&b, 0))
        } else {
            le64(&b, 0)
        })
    }

    /// `test_object_*`: the entry at `p` against the probe. An offset is
    /// compared without reading the entry. The system's error stops the
    /// bisect; an entry that can't be read is `Invalid`.
    fn test_object(&self, p: u64, probe: Probe) -> Result<Test> {
        let value = if probe.key == Key::Offset {
            p
        } else {
            match self.entry(p) {
                Ok(e) => match probe.key {
                    Key::Seqnum => e.seqnum,
                    Key::Monotonic => e.monotonic,
                    _ => e.realtime,
                },
                Err(e) if e.is_io() => return Err(e),
                Err(e) => return Ok(Test::Invalid(e)),
            }
        };
        Ok(match value.cmp(&probe.needle) {
            std::cmp::Ordering::Less => Test::Left,
            std::cmp::Ordering::Equal => Test::Found,
            std::cmp::Ordering::Greater => Test::Right,
        })
    }

    /// `generic_array_bisect_step`, going down: tests item `i` and moves
    /// the bounds. An item that isn't a readable entry cuts the array short
    /// there (its error goes to `met`), or, at the left bound, ends the
    /// bisect with nothing found. A zero item does the same, unreported: it
    /// is a slot never written, which the walks skip without a word
    /// (Difference 8).
    fn bisect_step(&self, i: u64, probe: Probe, b: &mut Bounds, met: &mut Met) -> Result<Stepped> {
        let p = self.array_item(b.array, i)?;
        let test = if p == 0 {
            None
        } else {
            Some(self.test_object(p, probe)?)
        };
        Ok(match test {
            None | Some(Test::Invalid(_)) => {
                met.cut = true;
                if let Some(Test::Invalid(e)) = test {
                    met.errors.push(e);
                }
                if i == b.left {
                    return Ok(Stepped::Previous);
                }
                b.m = i;
                b.right = i - 1;
                Stepped::Right
            }
            Some(Test::Found | Test::Right) => {
                b.right = i;
                Stepped::Right
            }
            Some(Test::Left) => {
                if i == b.m - 1 {
                    return Ok(Stepped::Next);
                }
                b.left = i + 1;
                Stepped::Left
            }
        })
    }
}
impl JournalFile {
    /// systemd v259's `generic_array_bisect` (journal-file.c) going down
    /// (`DIRECTION_DOWN`): the first item of the chain at `first` (`n`
    /// items) that the probe finds at or after its needle, as its offset
    /// and its index in the chain. Followed step for step, because on a
    /// chain that isn't in order (a 249 file whose clock stepped back) the
    /// result is wherever systemd's probes land, and journalctl's forward
    /// page starts there:
    /// - a cached chain (`cache`) starts at the cached array when that
    ///   array's first item tests left of the needle;
    /// - each array's last item is tested first: left of the needle moves
    ///   on to the next array;
    /// - in a cached array, the items beside the last index are tested
    ///   next;
    /// - then halving, `(left + right) / 2`;
    /// - an item that isn't a readable entry cuts the array short there,
    ///   or, at the left bound, ends with nothing found (going down, systemd
    ///   doesn't return to the previous array). Its error goes to `met`;
    ///   systemd only logs it.
    ///
    /// Why not std's `partition_point` or `binary_search_by`: their probe
    /// order is unspecified, and on input out of order the probe order is
    /// the result; they also know nothing of chained arrays, the cached
    /// array and its last index, or cutting an array short.
    ///
    /// # Errors
    ///
    /// An entry array or item that can't be read, or a first item of 0
    /// where the result is taken (systemd's `-EBADMSG`).
    pub(crate) fn bisect(
        &self,
        first: u64,
        items: u64,
        probe: Probe,
        cache: &mut ChainCache,
        met: &mut Met,
    ) -> Result<Option<Found>> {
        if items == 0 {
            return Ok(None);
        }
        // systemd's `a`, `n` and `t`: the array, the items from it on, and
        // the items before it.
        let (mut array, mut left_items, mut before) = (first, items, 0u64);
        let mut last_index = u64::MAX;
        let cached = cache.get(first);
        if let Some(ci) = cached
            && left_items > ci.total
            && ci.begin != 0
        {
            match self.test_object(ci.begin, probe)? {
                Test::Left => {
                    array = ci.array;
                    left_items -= ci.total;
                    before = ci.total;
                    last_index = ci.last_index;
                }
                Test::Invalid(e) => met.errors.push(e),
                Test::Right | Test::Found => {}
            }
        }
        let width = self.array_item_size();
        while array != 0 {
            let (size, next) = self.array_head(array)?;
            let capacity = (size - ENTRY_ARRAY_HEADER) / width;
            let count = capacity.min(left_items);
            if count == 0 {
                return Ok(None);
            }
            let mut b = Bounds {
                array,
                m: count,
                left: 0,
                right: count - 1,
            };
            let r = self.bisect_step(b.right, probe, &mut b, met)?;
            if r == Stepped::Previous {
                return Ok(None);
            }
            if r == Stepped::Right {
                // The neighbours of the cached last index first.
                if last_index > 0 && b.left < last_index - 1 && last_index - 1 < b.right {
                    let r = self.bisect_step(last_index - 1, probe, &mut b, met)?;
                    if r == Stepped::Previous {
                        return Ok(None);
                    }
                }
                if last_index < u64::MAX && b.left < last_index + 1 && last_index + 1 < b.right {
                    let r = self.bisect_step(last_index + 1, probe, &mut b, met)?;
                    if r == Stepped::Previous {
                        return Ok(None);
                    }
                }
                loop {
                    if b.left == b.right {
                        // An array cut short: its last item left hasn't
                        // been tested yet.
                        if b.m != count {
                            let r = self.bisect_step(b.left, probe, &mut b, met)?;
                            if matches!(r, Stepped::Previous | Stepped::Next) {
                                return Ok(None);
                            }
                        }
                        return self
                            .bisect_found(first, array, before, b.left, cache)
                            .map(Some);
                    }
                    let mid = u64::midpoint(b.left, b.right);
                    let r = self.bisect_step(mid, probe, &mut b, met)?;
                    if matches!(r, Stepped::Previous | Stepped::Next) {
                        return Ok(None);
                    }
                }
            }
            // `Next`: every item of this array is left of the needle.
            if capacity >= left_items {
                return Ok(None);
            }
            left_items -= capacity;
            before += capacity;
            last_index = u64::MAX;
            array = forward(&self.path, array, size, next)?;
        }
        Ok(None)
    }

    /// `generic_array_bisect`'s `found:` label: caches where the bisect
    /// ended and returns the item.
    fn bisect_found(
        &self,
        first: u64,
        array: u64,
        total: u64,
        i: u64,
        cache: &mut ChainCache,
    ) -> Result<Found> {
        let zero = || {
            self.error(ReadErrorKind::Corrupt(format!(
                "entry array {array:#x} lists 0"
            )))
        };
        let begin = self.array_item(array, 0)?;
        if begin == 0 {
            return Err(zero());
        }
        cache.put(ChainItem {
            first,
            array,
            begin,
            total,
            last_index: i,
        });
        let p = self.array_item(array, i)?;
        if p == 0 {
            return Err(zero());
        }
        Ok(Found {
            offset: p,
            index: total + i,
        })
    }

    /// systemd v259's `generic_array_bisect_for_data` going down, or
    /// `generic_array_bisect` for the main list: the first entry of `list`
    /// at or after the probe's needle, as its offset and its index in the
    /// list (the extra is 0). A DATA object's extra is tested first: at or
    /// after the needle it is the result, and the chain isn't read.
    ///
    /// # Errors
    ///
    /// As `bisect`, and an extra that isn't a readable entry (systemd
    /// returns its error).
    pub(crate) fn bisect_list(
        &self,
        list: &EntryList,
        probe: Probe,
        cache: &mut ChainCache,
        met: &mut Met,
    ) -> Result<Option<Found>> {
        let Some(extra) = list.extra else {
            return self.bisect(list.first, list.n, probe, cache, met);
        };
        match self.test_object(extra, probe)? {
            Test::Found | Test::Right => {
                return Ok(Some(Found {
                    offset: extra,
                    index: 0,
                }));
            }
            Test::Invalid(e) => return Err(e),
            Test::Left => {}
        }
        Ok(self
            .bisect(list.first, list.n, probe, cache, met)?
            .map(|f| Found {
                index: f.index + 1,
                ..f
            }))
    }

    /// The entries of `list` from its index `from` on, in file order.
    pub(crate) fn entries_from(&self, list: &EntryList, from: u64) -> EntriesFwd<'_> {
        EntriesFwd::new(self, list, from)
    }
}

/// An entry list read forward from an index, oldest first: the extra (a
/// DATA object's in-line entry), then the chain's arrays in link order,
/// read in chunks. The rules are `EntriesRev`'s, the other way: a zero item
/// is skipped (Difference 8), an item that can't be an entry offset is
/// refused, a repeat is skipped, and an item lower than the one before
/// leaves the rest of its array (reported), the walk going on with the next
/// array, its order checked afresh. Why not `entries_since`: that reads
/// the main array only, and stops at the first item it can't use, for the
/// follow to wait on.
#[derive(Debug)]
pub(crate) struct EntriesFwd<'a> {
    f: &'a JournalFile,
    extra: Option<u64>,
    /// The array being read, its size and link; 0 when the chain is done.
    at: u64,
    size: u64,
    link: u64,
    /// The chain index of the array's first item, and of the next to read.
    base: u64,
    next: u64,
    /// The chain's items (capped by what the arena could hold).
    n: u64,
    buf: std::collections::VecDeque<u64>,
    last: Option<u64>,
    /// An error met finding the start, yielded first.
    failed: Option<ReadError>,
}

impl<'a> EntriesFwd<'a> {
    fn new(f: &'a JournalFile, list: &EntryList, from: u64) -> Self {
        let n = list.n.min((f.limit.get() - f.header.size) / ENTRY_HEADER);
        let mut it = Self {
            f,
            extra: None,
            at: 0,
            size: 0,
            link: 0,
            base: 0,
            next: 0,
            n,
            buf: std::collections::VecDeque::new(),
            last: None,
            failed: None,
        };
        // The chain index to start at: the extra is index 0 of a DATA list.
        let chain_from = match list.extra {
            Some(extra) if from == 0 => {
                it.extra = Some(extra);
                0
            }
            Some(_) => from - 1,
            None => from,
        };
        it.next = chain_from;
        let (mut a, mut base) = (list.first, 0u64);
        let item = f.array_item_size();
        while a != 0 && base < n {
            let (size, link) = match f.array_head(a) {
                Ok(head) => head,
                Err(e) => {
                    it.failed = Some(e);
                    return it;
                }
            };
            let cap = (size - ENTRY_ARRAY_HEADER) / item;
            if chain_from < base + cap {
                (it.at, it.size, it.link, it.base) = (a, size, link, base);
                return it;
            }
            base += cap;
            match forward(&f.path, a, size, link) {
                Ok(next) => a = next,
                Err(e) => {
                    it.failed = Some(e);
                    return it;
                }
            }
        }
        it
    }

    /// The next array of the chain, or done.
    fn next_array(&mut self) -> Option<Result<()>> {
        let end = self.base + (self.size - ENTRY_ARRAY_HEADER) / self.f.array_item_size();
        let a = match forward(&self.f.path, self.at, self.size, self.link) {
            Ok(a) => a,
            Err(e) => {
                self.at = 0;
                return Some(Err(e));
            }
        };
        self.at = 0;
        if a == 0 || end >= self.n {
            return None;
        }
        match self.f.array_head(a) {
            Ok((size, link)) => {
                (self.at, self.size, self.link, self.base) = (a, size, link, end);
                self.next = self.next.max(end);
                Some(Ok(()))
            }
            Err(e) => Some(Err(e)),
        }
    }
}

impl Iterator for EntriesFwd<'_> {
    type Item = Result<u64>;

    fn next(&mut self) -> Option<Result<u64>> {
        if let Some(e) = self.failed.take() {
            return Some(Err(e));
        }
        if let Some(extra) = self.extra.take() {
            if !self.f.plausible_entry(extra) {
                return Some(Err(self.f.error(ReadErrorKind::Corrupt(format!(
                    "in-line entry {extra:#x} is not an entry offset"
                )))));
            }
            self.last = Some(extra);
            return Some(Ok(extra));
        }
        let item = self.f.array_item_size();
        loop {
            if let Some(off) = self.buf.pop_front() {
                if off == 0 {
                    continue;
                }
                if !self.f.plausible_entry(off) {
                    return Some(Err(self.f.error(ReadErrorKind::Corrupt(format!(
                        "entry array {:#x} lists {off:#x}, not an entry offset",
                        self.at
                    )))));
                }
                // One comparison: a repeat skipped, a lower item out of
                // order.
                match self.last.map(|last| off.cmp(&last)) {
                    Some(std::cmp::Ordering::Equal) => continue,
                    Some(std::cmp::Ordering::Less) => {
                        // Out of order: leave the rest of this array, and
                        // start the next one afresh, as `EntriesRev` does:
                        // one bogus high item would otherwise make every
                        // later item look out of order (file-M1).
                        self.buf.clear();
                        self.last = None;
                        self.next = self.base + (self.size - ENTRY_ARRAY_HEADER) / item;
                        return Some(Err(self.f.error(ReadErrorKind::Corrupt(format!(
                            "entry array {:#x} is out of order",
                            self.at
                        )))));
                    }
                    _ => {}
                }
                self.last = Some(off);
                return Some(Ok(off));
            }
            if self.at == 0 || self.next >= self.n {
                return None;
            }
            let end = self.base + (self.size - ENTRY_ARRAY_HEADER) / item;
            if self.next >= end {
                match self.next_array()? {
                    Ok(()) => continue,
                    Err(e) => return Some(Err(e)),
                }
            }
            let k = (end.min(self.n) - self.next).min(CHUNK_ITEMS);
            let mut chunk = [0u8; CHUNK_ITEMS_LEN * 8];
            let byte_len = match self.f.to_usize(k * item) {
                Ok(n) => n,
                Err(e) => {
                    self.next = end;
                    return Some(Err(e));
                }
            };
            match self.f.read_into(
                self.at + ENTRY_ARRAY_HEADER + (self.next - self.base) * item,
                &mut chunk[..byte_len],
            ) {
                Ok(()) => {
                    self.buf
                        .extend(array_items(&chunk[..byte_len], self.f.header.compact()));
                    self.next += k;
                }
                Err(e) => {
                    // This array can't be read: on with the next.
                    self.next = end;
                    return Some(Err(e));
                }
            }
        }
    }
}

/// Where a forward read of the file's entry array chain stopped (for
/// following): the array object at `at`, whose first item is the chain's
/// item number `base`. Arrays are only appended and linked forward, so a
/// later read resumes there instead of walking the chain from its head.
#[derive(Debug, Clone, Copy)]
pub struct ArrayCursor {
    at: u64,
    base: u64,
}

impl ArrayCursor {
    /// The chain's item number of its array's first item: a read from an
    /// item before it starts again from the chain's head.
    pub(crate) fn base(self) -> u64 {
        self.base
    }
}

/// The follow's reads.
impl JournalFile {
    /// The offsets of the entries numbered `from` up to the header's
    /// `n_entries` in the file's entry array chain (the list of every
    /// entry, in file order), reading only those items, at most
    /// `CHUNK_ITEMS` (512) of them: a longer backlog is read a chunk per call,
    /// so neither the read nor the list grows with it. `cursor` is where
    /// the last call stopped, and is updated. The header must be fresh
    /// (`refresh`): journald writes the item before it raises `n_entries`
    /// (`journal_file_link_entry`), so every item below it is there.
    ///
    /// An item that can't be an entry offset (`plausible_entry`: a zero
    /// slot never written, as after an unclean shutdown, or a bogus value)
    /// is returned as it is and the read stops after it: the caller
    /// decides whether to wait for it or skip it (`EntriesRev` skips a
    /// zero and reports a bogus one). Stopping there also keeps a bogus
    /// high item from making the good items after it look out of order.
    ///
    /// Why not `EntriesRev`: it learns the whole chain's shape and walks
    /// back from the end, for the newest N; a follow reads forward from a
    /// position it already holds, a few items per wake.
    ///
    /// # Errors
    ///
    /// An entry array that can't be read, a link that doesn't point
    /// forward, or items out of order.
    pub fn entries_since(&self, cursor: &mut Option<ArrayCursor>, from: u64) -> Result<Vec<u64>> {
        let to = self.header.n_entries.min(from.saturating_add(CHUNK_ITEMS));
        self.entries_between(cursor, from, (to, self.header.entry_array_offset))
    }

    /// `entries_since`, up to the count and from the list head `now` gives
    /// instead of the header's: one read again since (`count_now`), which
    /// also raised the arena's bound to what that header gave.
    ///
    /// # Errors
    ///
    /// As `entries_since`.
    pub(crate) fn entries_between(
        &self,
        cursor: &mut Option<ArrayCursor>,
        from: u64,
        now: (u64, u64),
    ) -> Result<Vec<u64>> {
        let (to, head) = now;
        let item = self.array_item_size();
        let n = to.min((self.limit.get() - self.header.size) / ENTRY_HEADER);
        // A cursor at offset 0 is a read made before the file had an entry
        // array: start from the head, which journald has linked since.
        let mut c = match *cursor {
            Some(c) if c.base <= from && c.at != 0 => c,
            _ => ArrayCursor { at: head, base: 0 },
        };
        let mut out: Vec<u64> = Vec::new();
        let mut index = from;
        while index < n && c.at != 0 {
            let (size, next) = self.array_head(c.at)?;
            let end = c.base.saturating_add((size - ENTRY_ARRAY_HEADER) / item);
            if index < end {
                let count = n.min(end) - index;
                let b = self.read(
                    c.at + ENTRY_ARRAY_HEADER + (index - c.base) * item,
                    count * item,
                )?;
                for off in array_items(&b, self.header.compact()) {
                    if !self.plausible_entry(off) {
                        out.push(off);
                        *cursor = Some(c);
                        return Ok(out);
                    }
                    self.check(out.last().is_none_or(|&last| off > last), || {
                        format!("entry array {:#x} is out of order", c.at)
                    })?;
                    out.push(off);
                    index += 1;
                }
                // Stopped at n inside this array: resume here next time.
                if index < end {
                    break;
                }
            }
            let next = forward(&self.path, c.at, size, next)?;
            if next == 0 {
                break;
            }
            c = ArrayCursor {
                at: next,
                base: end,
            };
        }
        *cursor = Some(c);
        Ok(out)
    }
}

/// A link from the object at `at` (`size` bytes) to the next in its
/// chain. journald appends objects and links a new one from an older one,
/// so the next object starts past this one's end: a link backwards or into
/// the object is corruption. Refusing it ends any cycle, and keeps a walk
/// reading each byte of the file at most once.
fn forward(path: &Path, at: u64, size: u64, next: u64) -> Result<u64> {
    if next == 0 || at.checked_add(size).is_some_and(|end| next >= end) {
        Ok(next)
    } else {
        Err(ReadError {
            path: Some(path.to_path_buf()),
            kind: ReadErrorKind::Corrupt(format!(
                "chain link {at:#x} -> {next:#x} doesn't point past the object"
            )),
        })
    }
}

/// `kind` met at `context` (`data 0x1f8`): the message's prefix, as the
/// prototype's anyhow context gave it.
pub(crate) fn in_context(context: &str, kind: ReadErrorKind) -> ReadErrorKind {
    match kind {
        ReadErrorKind::Corrupt(m) => ReadErrorKind::Corrupt(format!("{context}: {m}")),
        ReadErrorKind::OverLimit { context: c, over } if c.is_empty() => ReadErrorKind::OverLimit {
            context: context.to_owned(),
            over,
        },
        ReadErrorKind::OverLimit { context: c, over } => ReadErrorKind::OverLimit {
            context: format!("{context}: {c}"),
            over,
        },
        ReadErrorKind::Io { context: c, source } => ReadErrorKind::Io {
            context: format!("{context}: {c}"),
            source,
        },
        other => other,
    }
}

fn corrupt(what: String) -> ReadErrorKind {
    ReadErrorKind::Corrupt(what)
}

fn over(context: &str, limit: usize) -> ReadErrorKind {
    ReadErrorKind::OverLimit {
        context: context.to_owned(),
        over: OverLimit { limit },
    }
}

/// `v` as a `usize`: always on the 64-bit targets sb builds for.
fn usize_of(v: u64) -> Result<usize, ReadErrorKind> {
    usize::try_from(v).map_err(|_| corrupt(format!("size {v} doesn't fit in memory")))
}

/// Decompress a DATA payload the way systemd's compress.c writes it:
/// xz as an .xz stream, LZ4 as a little-endian u64 size then one LZ4 block,
/// zstd as a frame.
#[cfg(test)]
fn decompress(flags: u8, raw: Vec<u8>) -> Result<Vec<u8>, ReadErrorKind> {
    decompress_within(flags, raw, DATA_SIZE_MAX, &mut 0)
}

/// As `decompress`, refusing output over `max` bytes (at most
/// `DATA_SIZE_MAX`), and adding to `cost` the bytes it allocated for output
/// or decoded, on success or failure.
#[cfg(test)]
fn decompress_within(
    flags: u8,
    raw: Vec<u8>,
    max: usize,
    cost: &mut usize,
) -> Result<Vec<u8>, ReadErrorKind> {
    if flags & (COMPRESSED_XZ | COMPRESSED_LZ4 | COMPRESSED_ZSTD) == 0 {
        if raw.len() > max {
            return Err(over("", max));
        }
        Ok(raw)
    } else {
        decompress_compressed(flags, &raw, max, cost, None)
    }
}

/// Decompress a compressed DATA payload (at least one compression bit set),
/// refusing output over `max` bytes and adding decoded/allocated bytes to
/// `cost`.
fn decompress_compressed(
    flags: u8,
    raw: &[u8],
    max: usize,
    cost: &mut usize,
    scratch: Option<&mut DecompressScratch>,
) -> Result<Vec<u8>, ReadErrorKind> {
    match flags & (COMPRESSED_XZ | COMPRESSED_LZ4 | COMPRESSED_ZSTD) {
        COMPRESSED_XZ => {
            // The memory limit fails before the dictionary is allocated, and
            // `read_counted_into` caps the output: a corrupt stream can't
            // exhaust memory.
            // https://docs.rs/lzma-rust2/0.25.0/lzma_rust2/struct.XzReader.html
            let mut dec = lzma_rust2::XzReader::new_mem_limit(raw, false, XZ_MEM_LIMIT_KB);
            let out = read_counted_into(
                &mut dec,
                max,
                raw.len().min(DECOMPRESS_PREALLOC_CAP),
                cost,
                scratch.map(|s| &mut s.chunk),
            )
            .map_err(|e| corrupt(format!("xz: {e}")))?;
            if out.len() > max {
                return Err(over("xz", max));
            }
            Ok(out)
        }
        COMPRESSED_LZ4 => {
            // Why not `lz4_flex::block::decompress_size_prepended`: it reads
            // a u32 size prefix, and journald writes a u64.
            if raw.len() < 8 {
                return Err(corrupt("short lz4 payload".into()));
            }
            let claim = le64(raw, 0);
            // The block is allocated at the claimed size before decoding.
            // An LZ4 block can't expand more than 255 times: past the
            // token, every byte of output beyond a literal costs at least
            // one length byte worth at most 255
            // (https://github.com/lz4/lz4/blob/dev/doc/lz4_Block_format.md).
            let most = (raw.len() as u64 - 8).saturating_mul(255);
            if claim > most || claim > DATA_SIZE_MAX as u64 {
                return Err(corrupt(format!(
                    "lz4 payload claims {claim} bytes from {}",
                    raw.len() - 8
                )));
            }
            if claim > max as u64 {
                return Err(over("lz4", max));
            }
            let size = usize_of(claim)?;
            // Allocated whole, before decoding.
            *cost += size;
            let out = lz4_flex::block::decompress(&raw[8..], size)
                .map_err(|e| corrupt(format!("lz4: {e}")))?;
            if out.len() != size {
                return Err(corrupt("lz4 size mismatch".into()));
            }
            Ok(out)
        }
        COMPRESSED_ZSTD => zstd(raw, max, cost, scratch),
        other => Err(corrupt(format!(
            "more than one compression flag ({other:#x})"
        ))),
    }
}

/// A zstd frame, decoded as sd-journal's `decompress_blob_zstd` (compress.c,
/// v255): it must declare its content size, and libzstd refuses output of
/// another length. ruzstd 0.9 doesn't check it, so it is checked here; and
/// a size over `max` is refused before decoding, so a lookup or a spent
/// budget decodes nothing.
fn zstd(
    raw: &[u8],
    max: usize,
    cost: &mut usize,
    scratch: Option<&mut DecompressScratch>,
) -> Result<Vec<u8>, ReadErrorKind> {
    let content = zstd_content_size(raw)
        .ok_or_else(|| corrupt("zstd: no content size in the frame".into()))?;
    // A 4-byte RLE block yields at most 128 KiB (RFC 8878,
    // Block_Maximum_Size): a larger claim than the stored bytes
    // allow is corruption, not a large payload.
    let most = (raw.len() as u64 / 4 + 1).saturating_mul(128 * 1024);
    if content > most {
        return Err(corrupt(format!(
            "zstd: the frame declares {content} bytes from {}",
            raw.len()
        )));
    }
    if content > max as u64 {
        return Err(over("zstd", max));
    }
    let content_len = usize_of(content)?;
    // ruzstd holds back up to a window of output until the frame
    // ends, so the window bounds the decoding no read returns.
    // journald's frames (one-shot ZSTD_compress) have a window
    // fitted to the content: allow twice the content, at least 1
    // KiB and at most ZSTD_WINDOW_MAX, and refuse a larger window as
    // corruption.
    let window = content.saturating_mul(2).clamp(1024, ZSTD_WINDOW_MAX);
    let prealloc = content_len.min(DECOMPRESS_PREALLOC_CAP);
    let decoded = match scratch {
        Some(s) if window <= ZSTD_REUSE_WINDOW_MAX => {
            // Reuse `FrameDecoder`'s scratch tables across frames within
            // `ZSTD_REUSE_WINDOW_MAX`; drop it on error so a corrupt frame
            // never leaves state behind.
            // https://docs.rs/ruzstd/0.9.1/ruzstd/decoding/struct.StreamingDecoder.html#method.new_with_decoder
            // https://docs.rs/ruzstd/0.9.1/ruzstd/decoding/struct.FrameDecoder.html#method.set_max_window_size
            let mut frame_dec = s.zstd.take().unwrap_or_default();
            frame_dec.set_max_window_size(window);
            let mut dec = ruzstd::decoding::StreamingDecoder::new_with_decoder(raw, &mut frame_dec)
                .map_err(|e| corrupt(format!("zstd: {e}")))?;
            let res = read_counted_into(&mut dec, content_len, prealloc, cost, Some(&mut s.chunk));
            if res.as_ref().is_ok_and(|out| out.len() == content_len) {
                s.zstd = Some(frame_dec);
            }
            res
        }
        other => {
            // https://docs.rs/ruzstd/0.9.1/ruzstd/decoding/struct.StreamingDecoder.html#method.new_with_max_window_size
            let mut dec = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(raw, window)
                .map_err(|e| corrupt(format!("zstd: {e}")))?;
            read_counted_into(
                &mut dec,
                content_len,
                prealloc,
                cost,
                other.map(|s| &mut s.chunk),
            )
        }
    };
    // Decoded only to the declared size (plus one byte, to see a
    // longer stream): ruzstd would go on to the last block.
    let out = match decoded {
        Ok(out) => out,
        Err(e) => {
            *cost += usize_of(window).unwrap_or(max).min(max);
            return Err(corrupt(format!("zstd: {e}")));
        }
    };
    if out.len() as u64 != content {
        return Err(corrupt(format!(
            "zstd: {} bytes decoded, the frame declares {content}",
            out.len()
        )));
    }
    Ok(out)
}

/// A zstd frame header's declared content size (RFC 8878,
/// `Frame_Header`): `None` when the frame has none, or its header is cut
/// short.
///
/// Why not ruzstd's parser: `read_frame_header` is in its `pub(crate)`
/// `frame` module, and the public `FrameDecoder::content_size()` gives 0
/// both for no declared size and for a declared 0, which sd-journal tells
/// apart (it refuses a frame without one). The size is also needed before
/// the decoder is built, to fit its maximum window to it.
fn zstd_content_size(raw: &[u8]) -> Option<u64> {
    let fhd = *raw.get(4)?;
    let single = fhd & 0x20 != 0;
    // Past the window descriptor, when there is one: the decoder reads
    // the window itself.
    let mut at = if single { 5 } else { 6 };
    at += [0, 1, 2, 4][usize::from(fhd & 3)];
    let fcs = |n: usize| -> Option<u64> {
        let mut b = [0u8; 8];
        b[..n].copy_from_slice(raw.get(at..at + n)?);
        Some(u64::from_le_bytes(b))
    };
    match (fhd >> 6, single) {
        (0, false) => None,
        (0, true) => fcs(1),
        (1, _) => Some(fcs(2)? + 256),
        (2, _) => fcs(4),
        _ => fcs(8),
    }
}

#[cfg(test)]
fn read_counted(dec: &mut impl Read, max: usize, cost: &mut usize) -> std::io::Result<Vec<u8>> {
    read_counted_into(dec, max, 0, cost, None)
}

/// Read a decoder's output up to `max + 1` bytes, adding each chunk to
/// `cost` as it arrives, so a stream that fails part way still spends
/// what it decoded. Why not `take(..).read_to_end`: it asks for ever
/// larger reads, and a streaming decoder decodes as much as a read asks
/// for into its own buffer before it can fail, so the bytes decoded
/// before a failure would never reach `cost`. Fixed 64 KiB reads keep
/// that to about one block.
fn read_counted_into(
    dec: &mut impl Read,
    max: usize,
    cap_hint: usize,
    cost: &mut usize,
    chunk: Option<&mut Vec<u8>>,
) -> std::io::Result<Vec<u8>> {
    const CHUNK_CAP: usize = 64 * 1024;
    let limit = max.saturating_add(1);
    let needed = CHUNK_CAP.min(limit);
    let mut stack = [0u8; 4096];
    let mut owned = Vec::new();
    let buf: &mut [u8] = if let Some(scratch) = chunk {
        if scratch.len() < needed {
            scratch.resize(needed, 0);
        }
        &mut scratch[..needed]
    } else if needed <= stack.len() {
        &mut stack[..needed]
    } else {
        owned.resize(needed, 0);
        &mut owned[..needed]
    };
    let mut out = Vec::with_capacity(cap_hint.min(limit));
    while out.len() <= max {
        let want = buf.len().min(limit - out.len());
        let n = dec.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        *cost += n;
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

/// `pread` into `buf` until it is full or the file ends; the bytes read.
/// Why not `FileExt::read_exact_at`: it fails on a short read, and a
/// header read asks for 272 bytes where 208 are a valid header.
fn read_up_to(file: &Handle, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match file.read_at(&mut buf[n..], offset + n as u64)? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn empty_header() -> Header {
    Header {
        compatible: 0,
        incompatible: 0,
        state: 0,
        file_id: [0; 16],
        machine_id: [0; 16],
        tail_entry_boot_id: [0; 16],
        seqnum_id: [0; 16],
        size: 0,
        arena_size: 0,
        data_hash_table_offset: 0,
        data_hash_table_size: 0,
        field_hash_table_offset: 0,
        field_hash_table_size: 0,
        tail_object_offset: 0,
        n_entries: 0,
        entry_array_offset: 0,
        tail_entry_realtime: 0,
        tail_entry_monotonic: 0,
        tail_entry_offset: None,
    }
}

pub(crate) fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

pub(crate) fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

fn id(b: &[u8], at: usize) -> [u8; 16] {
    b[at..at + 16].try_into().expect("16 bytes")
}

/// A 128-bit id as systemd prints it: 32 lowercase hex digits.
#[must_use]
pub fn hex_id(id: &[u8; 16]) -> String {
    hex::encode(id)
}

#[cfg(test)]
mod tests;
