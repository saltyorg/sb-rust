use super::*;
use crate::testing::crafted::*;
use std::os::unix::fs::FileExt;

/// [`assert_corrupt`], from the entry rules: the entry's own message,
/// not another object's of the same words.
#[track_caller]
fn assert_corrupt_entry(err: &ReadError, what: &str) {
    assert_corrupt(err, what);
    assert!(
        matches!(err.kind(), ReadErrorKind::Corrupt(message) if message.starts_with("entry ")),
        "not an entry's: {err}"
    );
}

/// `err` is corruption ([`ReadErrorKind::Corrupt`]) and says `what`:
/// the rule that refused it, not another failure.
#[track_caller]
fn assert_corrupt(err: &ReadError, what: &str) {
    assert!(
        matches!(err.kind(), ReadErrorKind::Corrupt(message) if message.contains(what)),
        "not corruption saying {what:?}: {err} ({:?})",
        err.kind()
    );
}

/// For `decompress_within`, which returns a bare kind.
fn is_over(kind: &ReadErrorKind) -> bool {
    matches!(kind, ReadErrorKind::OverLimit { .. })
}

/// A regular (not compact) file: a 272-byte header, then one entry
/// array per element of `arrays`, each linked to the next. The items
/// are bare offsets: the chain walk doesn't read the entries they
/// point to. Built with the crafted-file builder; the prototype wrote
/// the same bytes by hand.
fn file_with_chain(arrays: &[&[u64]]) -> (tempfile::NamedTempFile, JournalFile) {
    let mut c = Crafted::new();
    let mut at = 272u64;
    for (k, items) in arrays.iter().enumerate() {
        let size = ENTRY_ARRAY_HEADER + 8 * items.len() as u64;
        let next = if k + 1 < arrays.len() { at + size } else { 0 };
        assert_eq!(c.array(items, items.len(), next), at);
        at += size;
    }
    // Room in the arena for the entries the offsets name, so the cap on
    // `n` (entries that fit the arena) doesn't bite.
    c.b.resize(c.b.len() + 128 * 1024, 0);
    c.write()
}

/// A file of entries with these realtimes (seqnums 1 on), linked in a
/// main chain of arrays with these capacities; and the entries.
fn bisect_file(reals: &[u64], caps: &[usize]) -> (tempfile::NamedTempFile, JournalFile, Vec<u64>) {
    let mut c = Crafted::new();
    let entries: Vec<u64> = reals
        .iter()
        .enumerate()
        .map(|(i, &real)| {
            // One item: an entry lists at least one DATA object.
            let e = c.entry(i as u64 + 1, &[8]);
            c.set(e + 24, real);
            e
        })
        .collect();
    let head = c.b.len() as u64;
    let mut at = head;
    let mut rest = &entries[..];
    for (k, &cap) in caps.iter().enumerate() {
        let size = ENTRY_ARRAY_HEADER + 8 * cap as u64;
        let next = if k + 1 < caps.len() { at + size } else { 0 };
        let (items, more) = rest.split_at(cap.min(rest.len()));
        assert_eq!(c.array(items, cap, next), at);
        rest = more;
        at += size;
    }
    c.set(H_N_ENTRIES, entries.len() as u64);
    c.set(H_ENTRY_ARRAY_OFFSET, head);
    let (t, f) = c.write();
    (t, f, entries)
}

fn realtime(needle: u64) -> Probe {
    Probe {
        key: Key::Realtime,
        needle,
    }
}

/// The first index at or after the needle, by systemd's bisect, with a
/// fresh cache.
fn landing(f: &JournalFile, needle: u64) -> Option<u64> {
    let mut met = Met::default();
    let got = f
        .bisect_list(
            &f.main_list(),
            realtime(needle),
            &mut ChainCache::default(),
            &mut met,
        )
        .expect("bisects");
    assert!(met.errors.is_empty(), "{met:?}");
    got.map(|f| f.index)
}

/// In order: the first entry at or after the needle, the first of
/// equal ones, none past the end; across chained arrays too.
#[test]
fn the_bisect_finds_the_first_entry_at_or_after() {
    let (_t, f, e) = bisect_file(&[10, 30, 30, 30, 50], &[5]);
    assert_eq!(f.main_list().first, f.header.entry_array_offset);
    for (needle, want) in [
        (5, Some(0)),
        (10, Some(0)),
        (30, Some(1)),
        (35, Some(4)),
        (50, Some(4)),
        (51, None),
    ] {
        assert_eq!(landing(&f, needle), want, "{needle}");
    }
    let mut met = Met::default();
    let got = f.bisect_list(
        &f.main_list(),
        realtime(35),
        &mut ChainCache::default(),
        &mut met,
    );
    assert_eq!(
        got.expect("bisects"),
        Some(Found {
            offset: e[4],
            index: 4
        })
    );
    let (_t, f, _e) = bisect_file(&[10, 20, 30, 40, 50, 60], &[2, 4]);
    for (needle, want) in [
        (15, Some(1)),
        (20, Some(1)),
        (25, Some(2)),
        (45, Some(4)),
        (60, Some(5)),
        (61, None),
    ] {
        assert_eq!(landing(&f, needle), want, "{needle}");
    }
    let (_t, f, _e) = bisect_file(&[], &[1]);
    assert_eq!(landing(&f, 1), None);
}

/// Out of order, the result is where systemd's probes land: realtimes
/// 10, 50, 5, 45 and the needle 40 test 45, then 50, then 10, and land
/// on 50; 10, 50, 20, 30, 45 land on 45.
#[test]
fn out_of_order_the_bisect_lands_where_systemds_does() {
    let (_t, f, _e) = bisect_file(&[10, 50, 5, 45], &[4]);
    assert_eq!(landing(&f, 40), Some(1));
    let (_t, f, _e) = bisect_file(&[10, 50, 20, 30, 45], &[5]);
    assert_eq!(landing(&f, 40), Some(4));
}

/// The chain cache: a bisect that ended in a later array starts the
/// next bisect of that chain there when that array's first item is
/// left of the needle, which out of order changes the result. Arrays
/// [10, 60] and [20, 30, 70, 80]: 75 lands on 80 and caches the second
/// array; then 25 starts there and lands on 30 (index 3), where a fresh
/// bisect lands on 60 (index 1). A bisect ending in the first array
/// isn't cached.
#[test]
fn the_chain_cache_starts_at_the_last_array() {
    let (_t, f, _e) = bisect_file(&[10, 60, 20, 30, 70, 80], &[2, 4]);
    let mut cache = ChainCache::default();
    let mut met = Met::default();
    let mut at = |needle, cache: &mut ChainCache| {
        f.bisect_list(&f.main_list(), realtime(needle), cache, &mut met)
            .expect("bisects")
            .map(|f| f.index)
    };
    assert_eq!(at(75, &mut cache), Some(5));
    assert_eq!(cache.items.len(), 1);
    assert_eq!(at(25, &mut cache), Some(3));
    assert_eq!(at(25, &mut ChainCache::default()), Some(1));
    // The cached array's first item right of the needle: from the head.
    assert_eq!(at(15, &mut cache), Some(1));
    let mut first = ChainCache::default();
    assert_eq!(at(5, &mut first), Some(0));
    assert!(first.items.is_empty());
}

/// The cached array's last index: its neighbours are tested before
/// halving, which out of order changes the result (traced against v259
/// and a model of it). Arrays [10, 15] and [20, 40, 30, 50, 70, 60]: 55
/// lands on index 6 and caches index 4; then 35 tests index 3 (the one
/// before it, 50) and lands on 3, where without that test, or with a
/// fresh cache, it lands on 5. Arrays [94, 32] and [36, 76, 35, 88]: 71
/// lands on 3 and caches index 1; then 75 tests index 2 (the one after
/// it) and lands on 5, where without that test it lands on 3.
#[test]
fn the_cached_last_index_is_tested_first() {
    let at = |f: &JournalFile, needle, cache: &mut ChainCache| {
        let mut met = Met::default();
        f.bisect_list(&f.main_list(), realtime(needle), cache, &mut met)
            .expect("bisects")
            .map(|found| found.index)
    };
    let (_t, f, _e) = bisect_file(&[10, 15, 20, 40, 30, 50, 70, 60], &[2, 6]);
    let mut cache = ChainCache::default();
    assert_eq!(at(&f, 55, &mut cache), Some(6));
    assert_eq!(cache.items[0].last_index, 4);
    assert_eq!(at(&f, 35, &mut cache), Some(3));
    assert_eq!(at(&f, 35, &mut ChainCache::default()), Some(5));
    let (_t, f, _e) = bisect_file(&[94, 32, 36, 76, 35, 88], &[2, 4]);
    let mut cache = ChainCache::default();
    assert_eq!(at(&f, 71, &mut cache), Some(3));
    assert_eq!(cache.items[0].last_index, 1);
    assert_eq!(at(&f, 75, &mut cache), Some(5));
}

/// A cached array whose first entry can't be read isn't jumped to: the
/// bisect starts from the chain's head, and the entry is reported
/// (systemd logs "Cached entry is corrupted, ignoring").
#[test]
fn an_unreadable_cached_start_is_not_jumped_to() {
    let (t, f, e) = bisect_file(&[10, 60, 20, 30, 70, 80], &[2, 4]);
    let mut cache = ChainCache::default();
    let mut met = Met::default();
    let got = f.bisect_list(&f.main_list(), realtime(75), &mut cache, &mut met);
    assert_eq!(got.expect("bisects").map(|found| found.index), Some(5));
    let w = std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open");
    FileExt::write_all_at(&w, &0u64.to_le_bytes(), e[2] + O_SIZE).expect("corrupt");
    let f = JournalFile::open(t.path()).expect("opens");
    let got = f.bisect_list(&f.main_list(), realtime(25), &mut cache, &mut met);
    assert_eq!(got.expect("bisects").map(|found| found.index), Some(1));
    assert_eq!(met.errors.len(), 1, "{met:?}");
}

/// The system's error reading a probed entry (here the file cut short
/// after it was opened) stops the bisect, where an entry that isn't
/// well-formed only cuts its array short.
#[test]
fn the_systems_error_stops_the_bisect() {
    let (t, f, e) = bisect_file(&[10, 20, 30, 40], &[4]);
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(e[2])
        .expect("truncate");
    let mut met = Met::default();
    let got = f.bisect_list(
        &f.main_list(),
        realtime(35),
        &mut ChainCache::default(),
        &mut met,
    );
    let err = got.expect_err("stopped");
    assert!(err.is_io(), "{err:?}");
}

/// The same with the array intact and the probed entry cut off: the
/// system's error reading the entry the bisect tests stops it, where an
/// entry that isn't well-formed would only cut the array short there.
#[test]
fn the_systems_error_reading_a_probed_entry_stops_the_bisect() {
    let (mut c, l) = journal(4);
    let (t, f) = c.write();
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(l.entries[2] + 8)
        .expect("truncate");
    let mut met = Met::default();
    let got = f.bisect_list(
        &f.main_list(),
        realtime(1_000_002),
        &mut ChainCache::default(),
        &mut met,
    );
    let err = got.expect_err("stopped");
    assert!(err.is_io(), "{err:?}");
}

/// The cache holds at most 20 chains, the oldest given up first; an
/// entry for a chain is updated in place.
#[test]
fn the_chain_cache_is_bounded() {
    let item = |first| ChainItem {
        first,
        array: first + 8,
        begin: 1,
        total: 1,
        last_index: 0,
    };
    let mut cache = ChainCache::default();
    for first in 1..=21 {
        cache.put(item(first));
    }
    assert_eq!(cache.items.len(), CHAIN_CACHE_MAX);
    assert!(cache.get(1).is_none() && cache.get(21).is_some());
    cache.put(ChainItem {
        total: 9,
        ..item(21)
    });
    assert_eq!(cache.get(21).map(|c| c.total), Some(9));
    assert_eq!(cache.items.len(), CHAIN_CACHE_MAX);
}

/// An item of 0 cuts its array short there, unreported: a needle left
/// of everything before it lands on the first; one right of it finds
/// nothing. A zero at the left bound ends the bisect.
#[test]
fn a_zero_item_cuts_the_array_short() {
    let (t, _f, e) = bisect_file(&[10, 20, 30, 40], &[4]);
    let at = JournalFile::open(t.path())
        .expect("opens")
        .header
        .entry_array_offset
        + ENTRY_ARRAY_HEADER;
    let zero = |items: &[usize]| {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(t.path())
            .expect("open");
        for &i in items {
            FileExt::write_all_at(&f, &[0; 8], at + 8 * i as u64).expect("zero");
        }
        JournalFile::open(t.path()).expect("opens")
    };
    let f = zero(&[1]);
    let mut met = Met::default();
    let mut cache = ChainCache::default();
    assert_eq!(
        f.bisect_list(&f.main_list(), realtime(5), &mut cache, &mut met)
            .expect("ok"),
        Some(Found {
            offset: e[0],
            index: 0
        })
    );
    assert_eq!(
        f.bisect_list(&f.main_list(), realtime(15), &mut cache, &mut met)
            .expect("ok"),
        None
    );
    // A zero slot is cut at without a word (Difference 8).
    assert!(met.errors.is_empty(), "{met:?}");
    let f = zero(&[0]);
    assert_eq!(
        f.bisect_list(&f.main_list(), realtime(5), &mut cache, &mut met)
            .expect("ok"),
        None
    );
}

/// A DATA object's list: its in-line entry tested first, the result
/// when at or after the needle (index 0); else the chain, indexes after
/// it. One that can't be read is the bisect's error. An empty list
/// finds nothing.
#[test]
fn a_data_lists_in_line_entry_comes_first() {
    let (_t, f, e) = bisect_file(&[10, 20, 30, 40], &[4]);
    let chain = f.header.entry_array_offset;
    let d = DataRef {
        offset: 0,
        n_entries: 4,
        entry_offset: e[0],
        entry_array_offset: chain,
    };
    let list = EntryList::of_data(&d);
    let mut met = Met::default();
    let mut at = |needle| {
        f.bisect_list(
            &list,
            realtime(needle),
            &mut ChainCache::default(),
            &mut met,
        )
        .map(|r| r.map(|f| f.index))
    };
    assert_eq!(at(10).expect("ok"), Some(0));
    assert_eq!(at(5).expect("ok"), Some(0));
    // The chain holds n - 1 items: 10, 20, 30.
    assert_eq!(at(25).expect("ok"), Some(3));
    assert_eq!(at(35).expect("ok"), None);
    let bad = EntryList::of_data(&DataRef {
        entry_offset: 8,
        ..d
    });
    assert!(
        f.bisect_list(&bad, realtime(5), &mut ChainCache::default(), &mut met)
            .is_err()
    );
    let empty = EntryList::of_data(&DataRef { n_entries: 0, ..d });
    assert_eq!(
        f.bisect_list(&empty, realtime(5), &mut ChainCache::default(), &mut met)
            .expect("ok"),
        None
    );
}

/// The forward reader: from an index, the extra first, then the chain
/// across arrays; a zero and a repeat are skipped; an item lower than
/// the one before leaves the rest of its array, reported, and the next
/// array is read.
#[test]
fn entries_are_read_forward_from_an_index() {
    let (_t, f, e) = bisect_file(&[10, 20, 30, 40, 50, 60], &[2, 4]);
    // Bounded, so a walk that never ends fails rather than hangs.
    let fwd = |list: &EntryList, from| -> Vec<std::result::Result<u64, String>> {
        f.entries_from(list, from)
            .take(16)
            .map(|r| r.map_err(|e| e.to_string()))
            .collect()
    };
    assert_eq!(
        fwd(&f.main_list(), 1),
        (1..6).map(|i| Ok(e[i])).collect::<Vec<_>>()
    );
    assert_eq!(fwd(&f.main_list(), 6), []);
    let chain = f.header.entry_array_offset;
    let d = DataRef {
        offset: 0,
        n_entries: 4,
        entry_offset: e[0],
        entry_array_offset: chain,
    };
    let list = EntryList::of_data(&d);
    // The test reuses the main chain, whose first item is the extra:
    // a repeat, read once.
    assert_eq!(fwd(&list, 0), [Ok(e[0]), Ok(e[1]), Ok(e[2])]);
    assert_eq!(fwd(&list, 2), [Ok(e[1]), Ok(e[2])]);
    // An in-line entry that can't be an entry's offset is refused.
    let bad = EntryList::of_data(&DataRef {
        entry_offset: 8,
        ..d
    });
    let got = fwd(&bad, 0);
    assert!(
        got[0]
            .as_ref()
            .is_err_and(|m| m.contains("not an entry offset")),
        "{got:?}"
    );
    // A zero, a repeat and an item out of order.
    let (_t, g) = file_with_chain(&[&[e[0], 0], &[e[1], e[1], e[0], e[3]], &[e[4]]]);
    let chain = EntryList {
        extra: None,
        first: 272,
        n: 7,
    };
    let got = g
        .entries_from(&chain, 0)
        .take(16)
        .map(|r| r.map_err(|e| e.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(got[..2], [Ok(e[0]), Ok(e[1])]);
    assert!(
        got[2]
            .as_ref()
            .is_err_and(|m| m.contains("is out of order")),
        "{got:?}"
    );
    assert_eq!(got[3], Ok(e[4]));
}

fn file_with_array(items: &[u64]) -> (tempfile::NamedTempFile, JournalFile) {
    file_with_chain(&[items])
}

/// A regular file whose arena is exactly `object`, at 272.
fn file_with_object(object: &[u8]) -> (tempfile::NamedTempFile, JournalFile) {
    let mut c = Crafted::new();
    c.b.extend_from_slice(object);
    c.write()
}

/// An object header: type and size.
fn object_bytes(kind: u8, size: u64, len: usize) -> Vec<u8> {
    let mut o = vec![0u8; len];
    o[0] = kind;
    o[8..16].copy_from_slice(&size.to_le_bytes());
    o
}

/// An entry smaller than the read guess, ending exactly at the arena's
/// end, reads whole.
#[test]
fn an_object_ending_at_the_arena_end_reads() {
    let mut o = object_bytes(OBJECT_ENTRY, 80, 80);
    o[16..24].copy_from_slice(&7u64.to_le_bytes()); // seqnum
    o[64..72].copy_from_slice(&4242u64.to_le_bytes()); // item
    let (_t, f) = file_with_object(&o);
    let e = f.entry(272).expect("reads");
    assert_eq!((e.seqnum, e.items), (7, vec![4242]));
}

#[test]
fn an_object_claiming_a_size_past_the_arena_is_refused() {
    let (_t, f) = file_with_object(&object_bytes(OBJECT_ENTRY, 4096, 80));
    let err = f.entry(272).expect_err("refused");
    assert!(err.to_string().contains("bad size"));
}

#[test]
fn an_object_with_no_room_for_its_header_is_refused() {
    let (_t, f) = file_with_object(&[0u8; 8]);
    let err = f.entry(272).expect_err("refused");
    assert!(err.to_string().contains("outside the arena"));
}

/// An incompatible flag this sb doesn't know: the file is in a newer
/// format than this sb understands, a newer sb is needed (journal
/// spec, "Format"), the flags named, the unknown ones apart.
#[test]
fn an_unknown_incompatible_flag_names_the_file() {
    let (t, _f) = file_with_array(&[]);
    let mut b = std::fs::read(t.path()).expect("read");
    // Two known flags beside two unknown ones, one the word's top bit:
    // the message names all of them, and the unknown ones apart.
    let flags = INCOMPAT_KEYED_HASH | INCOMPAT_COMPACT | 1 << 5 | 1 << 31;
    b[12..16].copy_from_slice(&flags.to_le_bytes());
    std::fs::write(t.path(), &b).expect("write");
    let err = JournalFile::open(t.path()).expect_err("refused");
    assert_eq!(
        err.to_string(),
        format!(
            "{}: its format is newer than this sb understands \
             (incompatible flags 0x80000034, unknown 0x80000020): a newer sb is needed to read it",
            t.path().display()
        )
    );
    // Named by the typed error, and first in its message.
    assert_eq!(err.path(), Some(t.path()));
    assert!(
        err.to_string()
            .starts_with(&format!("{}: ", t.path().display()))
    );
}

// Bad object sizes.

#[test]
fn an_object_of_size_zero_is_refused() {
    let (mut c, l) = journal(3);
    c.set(l.entries[1] + O_SIZE, 0);
    let (_t, f) = c.write();
    assert!(f.entry(l.entries[1]).is_err());
}

#[test]
fn an_object_size_that_overflows_is_refused() {
    let (mut c, l) = journal(3);
    c.set(l.entries[1] + O_SIZE, u64::MAX);
    c.set(l.messages[1] + O_SIZE, u64::MAX - 7);
    let (_t, f) = c.write();
    assert!(f.entry(l.entries[1]).is_err());
    assert!(f.data_payload(l.messages[1]).is_err());
}

#[test]
fn an_entry_shorter_than_its_header_is_refused() {
    let (mut c, l) = journal(3);
    c.set(l.entries[1] + O_SIZE, ENTRY_HEADER - 8);
    let (_t, f) = c.write();
    assert!(f.entry(l.entries[1]).is_err());
}

#[test]
fn a_data_object_shorter_than_its_header_is_refused() {
    let (mut c, l) = journal(3);
    c.set(l.messages[1] + O_SIZE, DATA_HEADER - 8);
    let (_t, f) = c.write();
    assert!(f.data_payload(l.messages[1]).is_err());
}

// Links pointing backwards, into an object, or outside the arena.

#[test]
fn a_hash_chain_linking_backwards_or_into_its_object_is_refused() {
    // Every DATA object chained in one bucket.
    let mut c = Crafted::new();
    c.hash_table(1);
    let a = c.data(b"A=1");
    let b = c.data(b"B=2");
    for next in [a, b, b + 16] {
        let mut c2 = Crafted { b: c.b.clone() };
        c2.set(b + D_NEXT_HASH, next);
        let (_t, f) = c2.write();
        assert!(f.find_data(b"C=3").is_err(), "next {next:#x}");
        assert!(f.all_data().is_err(), "next {next:#x}");
    }
}

#[test]
fn a_hash_chain_leaving_the_arena_is_refused() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let a = c.data(b"A=1");
    let end = c.b.len() as u64;
    c.set(a + D_NEXT_HASH, end + 64);
    let (_t, f) = c.write();
    // The bucket's first object reads; the link after it doesn't.
    assert!(f.find_data(b"A=1").expect("A=1 before the link").is_some());
    let err = f.find_data(b"C=3").expect_err("refused");
    assert_corrupt(&err, "outside the arena");
}

// Offsets that overflow.

#[test]
fn offsets_near_the_top_of_u64_are_refused() {
    let (mut c, l) = journal(3);
    let top = !7u64;
    let (_t, f) = c.write();
    assert!(f.entry(l.entries[0]).is_ok());
    assert!(f.data_payload(l.messages[0]).is_ok());
    for at in [top, top - 8, top - 16] {
        assert_corrupt(&f.entry(at).expect_err("an entry"), "outside the arena");
        assert_corrupt(
            &f.data_payload(at).expect_err("a payload"),
            "outside the arena",
        );
    }
}

#[test]
fn a_hash_table_offset_that_overflows_is_refused() {
    let top = !15u64;
    for (offset, size) in [(top, 16), (top, top), (400, top)] {
        let (mut c, _l) = journal(3);
        c.set(H_HASH_TABLE_OFFSET, offset);
        c.set(H_HASH_TABLE_SIZE, size);
        let (_t, f) = c.write();
        assert!(f.find_data(b"U=x").is_err(), "{offset:#x} {size:#x}");
        assert!(f.all_data().is_err(), "{offset:#x} {size:#x}");
    }
}

// A growing or truncated file.

/// journald appends while we read: an object past the arena as it
/// was at open, named by a link read later, is read once the file and
/// its arena have grown, as sd-journal re-stats.
#[test]
fn an_object_appended_after_open_is_read() {
    let (mut c, _l) = journal(2);
    let (t, f) = c.write();
    let late = c.data(b"LATE=1");
    c.set(H_ARENA_SIZE, c.b.len() as u64 - 272);
    std::fs::write(t.path(), &c.b).expect("grow");
    assert_eq!(f.data_payload(late).expect("read after growth"), b"LATE=1");
}

/// Grow `t` to hold every object of `c`, raising its arena to match.
fn grow_to(c: &mut Crafted, t: &tempfile::NamedTempFile) {
    c.set(H_ARENA_SIZE, c.b.len() as u64 - 272);
    std::fs::write(t.path(), &c.b).expect("grow");
}

/// Security audit (Task 11, M1): journald raises the arena, then links
/// the new object, so a link read after the open can name an object
/// that starts at the arena's end as it was then. Its fixed fields
/// are read whole once the arena has grown, never sliced out of the
/// 16-byte object header the first read could hold. Here, a DATA
/// object linked into a lookup's hash chain.
#[test]
fn a_data_object_appended_at_the_arena_end_is_found() {
    let mut c = Crafted::new();
    c.hash_table(1);
    c.data(b"A=1");
    let (t, f) = c.write();
    let late = c.data(b"MESSAGE=a");
    grow_to(&mut c, &t);
    let found = f.find_data(b"MESSAGE=a").expect("reads").expect("found");
    assert_eq!(found.offset, late);
}

/// As above (M1), for an entry array appended to a value's list.
#[test]
fn an_entry_array_appended_at_the_arena_end_is_walked() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"U=x");
    let e1 = c.entry(1, &[d]);
    let e2 = c.entry(2, &[d]);
    c.set(d + D_ENTRY_OFFSET, e1);
    c.set(d + D_N_ENTRIES, 1);
    let (t, f) = c.write();
    let array = c.array(&[e2], 4, 0);
    c.set(d + D_N_ENTRIES, 2);
    c.set(d + D_ENTRY_ARRAY, array);
    grow_to(&mut c, &t);
    let d = f.find_data(b"U=x").expect("reads").expect("found");
    let entries: Vec<u64> = f.entries_of_rev(&d).map(|e| e.expect("reads")).collect();
    assert_eq!(entries, [e2, e1]);
}

/// As above (M1), for a FIELD object appended to its bucket, and the
/// DATA object it lists, appended just before it.
#[test]
fn a_field_appended_at_the_arena_end_lists_its_values() {
    let mut c = Crafted::new();
    c.hash_table(1);
    c.field_table(1);
    c.data(b"A=1");
    let (t, f) = c.write();
    let boot = c.data(&[b"_BOOT_ID=".as_slice(), &[b'a'; 32]].concat());
    c.field(b"_BOOT_ID", &[boot]);
    grow_to(&mut c, &t);
    let values = f.field_values(b"_BOOT_ID", 64).expect("reads");
    let offsets: Vec<u64> = values.iter().map(|(d, _)| d.offset).collect();
    assert_eq!(offsets, [boot]);
}

/// New in the crate: a file cut short after it was opened (a vacuum,
/// or a copy cut off) is an I/O error from pread, never a panic or a
/// SIGBUS; once the header is read again, what lies before the cut
/// reads.
#[test]
fn a_file_truncated_after_open_is_an_io_error() {
    let (mut c, l) = journal(3);
    let (t, f) = c.write();
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(l.messages[2] + 8)
        .expect("truncate");
    let err = f.data_payload(l.messages[2]).expect_err("cut");
    let ReadErrorKind::Io { context, source } = err.kind() else {
        panic!("not an I/O error: {err}");
    };
    assert_eq!(context, &format!("read at {:#x}", l.messages[2]));
    assert_eq!(source.kind(), std::io::ErrorKind::UnexpectedEof);
    // A read near the cut can reach past it until the header is read
    // again, which caps the arena at the file's new length.
    let mut f = f;
    f.refresh().expect("refresh");
    assert_eq!(
        f.data_payload(l.messages[1]).expect("before the cut"),
        b"MESSAGE=m1"
    );
    let err = f.data_payload(l.messages[2]).expect_err("past the cut");
    assert!(err.to_string().contains("outside the arena"), "{err}");
}

#[test]
fn a_file_cut_inside_its_header_is_refused() {
    let (mut c, _l) = journal(1);
    let (t, _f) = c.write();
    for len in [0, 8, 207] {
        std::fs::OpenOptions::new()
            .write(true)
            .open(t.path())
            .expect("open")
            .set_len(len)
            .expect("truncate");
        assert!(JournalFile::open(t.path()).is_err(), "{len}");
    }
}

// Bad hash-table sizes.

#[test]
fn a_hash_table_inside_the_header_is_refused() {
    let (mut c, _l) = journal(3);
    c.set(H_HASH_TABLE_OFFSET, 16);
    let (_t, f) = c.write();
    assert!(f.find_data(b"U=x").is_err());
}

/// No table at all (offset and size zero) is valid: nothing is found.
#[test]
fn no_hash_table_finds_nothing() {
    let (mut c, _l) = journal(3);
    c.set(H_HASH_TABLE_OFFSET, 0);
    c.set(H_HASH_TABLE_SIZE, 0);
    let (_t, f) = c.write();
    assert!(f.find_data(b"U=x").expect("valid").is_none());
    assert_eq!(f.all_data().expect("valid"), [] as [(u64, u64); 0]);
}

/// journald puts a DATA object in bucket `hash % buckets`; one found in
/// another bucket is corruption. Checking it also stops many buckets
/// sharing one long chain, which would make `all_data` quadratic.
#[test]
fn a_data_object_in_the_wrong_bucket_is_corruption() {
    let (mut c, l) = journal(3);
    let table = c.get(H_HASH_TABLE_OFFSET);
    let right = c.get(l.shared + D_HASH) % 7;
    let wrong = (right + 1) % 7;
    let (_t0, clean) = c.write();
    assert!(clean.all_data().is_ok(), "the file before the plant");
    c.set(table + wrong * 16, l.shared);
    let (_t, f) = c.write();
    assert_corrupt(&f.all_data().expect_err("refused"), "not its own");
}

// Compressed payloads.

/// An LZ4 payload's first 8 bytes claim its decompressed size. LZ4
/// expands at most 255 times (each length byte adds at most 255), so
/// a claim past that is refused before anything is allocated.
#[test]
fn an_lz4_size_claim_beyond_what_the_block_can_hold_is_refused() {
    for claim in [700u64 << 20, (DATA_SIZE_MAX as u64) + 1, u64::MAX] {
        let mut raw = claim.to_le_bytes().to_vec();
        raw.extend_from_slice(&[0x10, b'x', 0, 0, 0]);
        let err = decompress(COMPRESSED_LZ4, raw).expect_err("refused");
        assert!(err.to_string().contains("lz4 payload claims"), "{err}");
    }
}

#[test]
fn a_zstd_frame_claiming_a_huge_window_is_refused() {
    // Magic, a descriptor with an 8-byte content size and no single
    // segment, a window descriptor of 2^41 bytes, the content size,
    // then an empty raw last block.
    let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0xc0, 0xf8];
    raw.extend_from_slice(&(1u64 << 41).to_le_bytes());
    raw.extend_from_slice(&[0x01, 0x00, 0x00]);
    assert!(decompress(COMPRESSED_ZSTD, raw).is_err());
}

/// Difference 5: a frame whose window is over 128 MiB is refused even
/// when its declared content would allow twice as much. Window
/// descriptor 0x8a: 2^27 plus 2/8 of it, 160 MiB; a 4-byte content
/// size of 100 MiB, which 800 RLE blocks of 128 KiB can hold.
#[test]
fn a_zstd_window_over_128_mib_is_refused() {
    let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x8a];
    raw.extend_from_slice(&(100u32 << 20).to_le_bytes());
    for i in 0..800u32 {
        let last = u32::from(i == 799);
        raw.extend_from_slice(&(((128 << 10) << 3) | (1 << 1) | last).to_le_bytes()[..3]);
        raw.push(b'x');
    }
    assert_eq!(
        zstd_content_size(&raw),
        Some(100 << 20),
        "the frame as described"
    );
    let mut cost = 0;
    // Not `expect_err`: a decoded payload is 100 MiB of Debug output.
    let Err(err) = decompress_within(COMPRESSED_ZSTD, raw, 256 << 20, &mut cost) else {
        panic!("a frame with a 160 MiB window was decoded");
    };
    assert!(!is_over(&err), "{err}");
    assert!(err.to_string().starts_with("zstd: "), "{err}");
    // Refused for its window, 160 MiB.
    assert!(err.to_string().contains("Requested: 167772160"), "{err}");
    assert_eq!(cost, 0, "nothing decoded");
}

/// A short message as `xz --format=xz --check=none` writes it.
fn xz_sample() -> Vec<u8> {
    let hex = concat!(
        // Stream header, block header.
        "fd377a585a000000ff12d9410200210116000000742fe5a3",
        // One LZMA2 chunk, its end and the block padding.
        "01000c4d4553534147453d68656c6c6f00000000",
        // Index, stream footer.
        "00011d0d8aa55ba106729e7a010000000000595a",
    );
    hex::decode(hex).expect("hex")
}

#[test]
fn the_xz_sample_decodes() {
    let out = decompress(COMPRESSED_XZ, xz_sample()).expect("xz");
    assert_eq!(out, b"MESSAGE=hello");
}

/// The block header's LZMA2 dictionary size raised to 3 GiB (property
/// 39), its CRC re-sealed: the decoder's memory limit refuses it
/// before the dictionary is allocated.
#[test]
fn an_xz_dictionary_beyond_the_memory_limit_is_refused() {
    let mut raw = xz_sample();
    raw[16] = 39;
    let crc = crc32fast::hash(&raw[12..20]);
    raw[20..24].copy_from_slice(&crc.to_le_bytes());
    let err = decompress(COMPRESSED_XZ, raw).expect_err("refused");
    assert!(err.to_string().contains("xz"), "{err}");
    // New in the crate: refused by the memory limit itself, in
    // lzma-rust2 0.25.0's words (src/xz/reader.rs).
    assert!(
        err.to_string()
            .contains("needed memory too big for mem_limit_kb"),
        "{err}"
    );
}

/// `MESSAGE=compress me, compress me, compress me ` 20 times, as
/// libzstd writes it (`zstd --no-check`, as journald's `ZSTD_compress`
/// does: the content size declared, no checksum). ruzstd's own encoder
/// leaves the content size out, which journald never does.
fn zstd_sample() -> Vec<u8> {
    let hex = concat!(
        "28b52ffd609802050100b04d4553534147453d636f6d",
        "7072657373206d652c2020020067a3aa44002713",
    );
    hex::decode(hex).expect("hex")
}

/// Every single-byte corruption and every truncation of a compressed
/// payload decodes to an error or to some bounded output; none panics.
#[test]
fn corrupted_compressed_payloads_fail_cleanly() {
    let text = b"MESSAGE=compress me, compress me, compress me ".repeat(20);
    let mut lz4 = (text.len() as u64).to_le_bytes().to_vec();
    lz4.extend_from_slice(&lz4_flex::block::compress(&text));
    let zstd = zstd_sample();
    assert_eq!(decompress(COMPRESSED_LZ4, lz4.clone()).expect("lz4"), text);
    assert_eq!(
        decompress(COMPRESSED_ZSTD, zstd.clone()).expect("zstd"),
        text
    );
    let samples = [
        (COMPRESSED_LZ4, lz4),
        (COMPRESSED_ZSTD, zstd),
        (COMPRESSED_XZ, xz_sample()),
    ];
    for (flag, good) in samples {
        for i in 0..good.len() {
            for x in [0x01, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[i] ^= x;
                if let Ok(out) = decompress(flag, bad) {
                    assert!(out.len() <= 64 * 1024, "flag {flag} byte {i}");
                }
            }
            if let Ok(out) = decompress(flag, good[..i].to_vec()) {
                assert!(out.len() <= 64 * 1024, "flag {flag} cut at {i}");
            }
        }
    }
}

/// A payload over the caller's limit is told apart from corruption,
/// through the error's kind, for every encoding.
#[test]
fn a_payload_over_the_limit_is_told_apart_from_corruption() {
    let text = b"MESSAGE=over the limit".to_vec();
    let mut lz4 = (text.len() as u64).to_le_bytes().to_vec();
    lz4.extend_from_slice(&lz4_flex::block::compress(&text));
    let zstd = zstd_sample();
    let mut c = Crafted::new();
    c.hash_table(3);
    let plain = c.data(&text);
    let lz4_data = c.data_raw(COMPRESSED_LZ4, &lz4, hash::jenkins64(&text));
    let zstd_data = c.data_raw(COMPRESSED_ZSTD, &zstd, hash::jenkins64(&text));
    let xz_data = c.data_raw(
        COMPRESSED_XZ,
        &xz_sample(),
        hash::jenkins64(b"MESSAGE=hello"),
    );
    let (_t, f) = c.write();
    for d in [plain, lz4_data, zstd_data, xz_data] {
        let err = f.data_payload_within(d, 5).expect_err("over");
        assert!(err.is_over_limit(), "{err}");
        assert!(f.data_payload_within(d, 1000).is_ok());
    }
    let mut bad = lz4.clone();
    bad[8] ^= 0xff;
    assert!(!is_over(
        &decompress_within(COMPRESSED_LZ4, bad, 100, &mut 0).expect_err("bad")
    ));
}

/// New in the crate: a candidate of the same length, read whole, is
/// compared by payload, not taken on its hash.
#[test]
fn a_lookup_passes_over_another_value_with_the_same_hash() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let want = b"U=x";
    c.data_raw(0, b"U=y", hash::jenkins64(want));
    let (_t, f) = c.write();
    assert!(f.find_data(want).expect("lookup").is_none());
}

/// A lookup reads each candidate with the looked-for hash only as far
/// as the value: a longer one, or a bomb, isn't decoded whole, and
/// isn't an error.
#[test]
fn a_lookup_passes_over_a_longer_object_with_the_same_hash() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let want = b"U=x";
    c.data_raw(0, b"U=xxxxxxxxxxxx", hash::jenkins64(want));
    let d = c.data(want);
    let (_t, f) = c.write();
    let found = f.find_data(want).expect("lookup").expect("found");
    assert_eq!(found.offset, d);
}

/// The content size, read as RFC 8878 lays the frame header out.
#[test]
fn zstd_sizes_are_read_from_the_frame_header() {
    let magic = [0x28, 0xb5, 0x2f, 0xfd];
    let frame = |rest: &[u8]| [&magic[..], rest].concat();
    // Window descriptor (exponent 7, mantissa 2: 128 KiB + 2/8 of
    // it), no content size.
    assert_eq!(zstd_content_size(&frame(&[0x00, 0x3a])), None);
    let blocks = [0x00, 0x3a, 1, 2, 3, 4, 5, 6, 7, 8];
    assert_eq!(zstd_content_size(&frame(&blocks)), None);
    // Window descriptor, then a 4-byte content size.
    assert_eq!(
        zstd_content_size(&frame(&[0x80, 0x00, 5, 0, 0, 0])),
        Some(5)
    );
    // Single segment: 1-byte, 2-byte (plus 256) content sizes.
    assert_eq!(zstd_content_size(&frame(&[0x20, 200])), Some(200));
    assert_eq!(zstd_content_size(&frame(&[0x60, 0x00, 0x01])), Some(512));
    // Single segment, a 1-byte dictionary id, then 4 bytes.
    assert_eq!(zstd_content_size(&frame(&[0xa1, 9, 1, 0, 0, 0])), Some(1));
    assert_eq!(zstd_content_size(&frame(&[0xe0, 1, 2])), None);
    assert_eq!(zstd_content_size(&zstd_sample()), Some(920));
}

/// A frame declaring 64 KiB and then decoding RLE blocks on and on is
/// corrupt: decoded only to its declared size, reported as an error,
/// not as a spent output limit, and spending little.
#[test]
fn a_zstd_frame_decoding_past_its_declared_size_is_corrupt() {
    // Window 128 KiB, a 4-byte content size of 64 KiB, then 100 RLE
    // blocks of 128 KiB each (type 1, the byte repeated).
    let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x38];
    raw.extend_from_slice(&(64u32 << 10).to_le_bytes());
    for i in 0..100u32 {
        let last = u32::from(i == 99);
        raw.extend_from_slice(&(((128 << 10) << 3) | (1 << 1) | last).to_le_bytes()[..3]);
        raw.push(b'x');
    }
    let mut cost = 0;
    let err = decompress_within(COMPRESSED_ZSTD, raw, 256 << 20, &mut cost).expect_err("long");
    assert!(!is_over(&err), "{err}");
    assert!(cost < 1 << 20, "spent {cost}");
}

/// A declared size the stored bytes can't hold is corruption.
#[test]
fn a_zstd_size_claim_beyond_the_stored_bytes_is_corruption() {
    let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0xa0];
    raw.extend_from_slice(&(100u32 << 20).to_le_bytes());
    raw.extend_from_slice(&[0x01, 0x00, 0x00]);
    let err = decompress_within(COMPRESSED_ZSTD, raw, 256 << 20, &mut 0).expect_err("claim");
    assert!(!is_over(&err), "{err}");
}

/// An entry with no items, or no sequence number, is corruption, as
/// sd-journal has it.
#[test]
fn an_entry_without_items_or_seqnum_is_refused() {
    let (mut c, l) = journal(2);
    let empty = c.entry(7, &[]);
    c.set(l.entries[1] + 16, 0);
    let (_t, f) = c.write();
    assert_corrupt_entry(&f.entry(empty).expect_err("no items"), "has a bad size");
    assert_corrupt(
        &f.entry(l.entries[1]).expect_err("no seqnum"),
        "has no sequence number",
    );
    assert!(f.entry(l.entries[0]).is_ok());
}

/// Security audit (Task 11, M2): an entry listing more items than an
/// output limit could show (each field shown spends a `Field`'s size) is
/// over that limit, refused from its first read, before its body is
/// read, so its size can't cost memory; at the bound it reads. Without
/// a bound (the tools) it reads too.
#[test]
fn an_entry_over_the_item_bound_is_refused_before_its_body_is_read() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"A=1");
    // 100 items: 1,664 bytes, past one `READ_GUESS` read.
    let big = c.entry(1, &[d; 100]);
    let t = c.file();
    let opener = Opener::default();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    assert_eq!(f.entry(big).expect("no bound").items.len(), 100);
    let held = std::mem::size_of::<crate::Field>();
    f.bound_entries(100 * held - 1);
    let before = opener.counts().preads;
    let err = f.entry(big).expect_err("over the bound");
    assert!(err.is_over_limit(), "{err}");
    assert!(err.to_string().contains("lists 100 items"), "{err}");
    assert!(
        matches!(err.kind(), ReadErrorKind::OverLimit { over, .. } if over.limit == 100 * held - 1),
        "{err}"
    );
    assert_eq!(opener.counts().preads, before + 1, "its head only");
    f.bound_entries(100 * held);
    assert_eq!(f.entry(big).expect("at the bound").items.len(), 100);
}

/// A frame decoding to another length than it declares is corrupt,
/// as libzstd and sd-journal have it; so is one declaring none.
#[test]
fn a_zstd_frame_must_decode_to_its_declared_size() {
    // Window 1 KiB, 4-byte content size, one raw last block of 3.
    let frame = |declared: u8| {
        let mut f = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x00, declared, 0, 0, 0];
        f.extend_from_slice(&((3u32 << 3) | 1).to_le_bytes()[..3]);
        f.extend_from_slice(b"A=1");
        f
    };
    assert_eq!(decompress(COMPRESSED_ZSTD, frame(3)).expect("good"), b"A=1");
    assert!(decompress(COMPRESSED_ZSTD, frame(2)).is_err());
    assert!(decompress(COMPRESSED_ZSTD, frame(9)).is_err());
    let mut none = frame(3);
    none[4] = 0x00;
    none.drain(6..10);
    assert!(decompress(COMPRESSED_ZSTD, none).is_err());
}

/// A trailing part item, or an entry running into the next one, is
/// corruption; the overlap is refused before the body is read.
#[test]
fn entries_with_part_items_or_overlapping_the_next_are_refused() {
    let (mut c, l) = journal(3);
    c.set(l.entries[0] + O_SIZE, c.get(l.entries[0] + O_SIZE) + 8);
    let (_t, f) = c.write();
    assert!(f.entry(l.entries[0]).is_err());
    assert!(f.entry_before(l.entries[1], l.entries[1] + 70).is_err());
    assert!(f.entry_before(l.entries[1], l.entries[2]).is_ok());
}

#[test]
fn two_compression_flags_are_refused() {
    let both = COMPRESSED_LZ4 | COMPRESSED_ZSTD;
    assert!(decompress(both, b"x".to_vec()).is_err());
}

// New in the crate: paths the prototype's file tests left to the
// container matrix or the query tests.

fn set_incompatible(c: &mut Crafted, flags: u32) {
    c.b[12..16].copy_from_slice(&flags.to_le_bytes());
}

/// New in the crate: a compact file's entry arrays hold 4-byte items,
/// walked back and read forward alike.
#[test]
fn a_compact_files_entry_arrays_hold_four_byte_items() {
    let mut c = Crafted::new();
    set_incompatible(&mut c, INCOMPAT_COMPACT);
    let items = [0x1000u32, 0x1008, 0x1010];
    let second_body: Vec<u8> = [0u64.to_le_bytes().as_slice(), &0x1018u32.to_le_bytes()].concat();
    // The first array: its object header, next link and three 4-byte
    // items, padded to 8.
    let second_at: u64 = 272 + (OBJECT_HEADER + 8 + 3 * 4).next_multiple_of(8);
    let mut body = second_at.to_le_bytes().to_vec();
    for i in items {
        body.extend_from_slice(&i.to_le_bytes());
    }
    let first = c.object(OBJECT_ENTRY_ARRAY, 0, &body);
    let second = c.object(OBJECT_ENTRY_ARRAY, 0, &second_body);
    assert_eq!((first, second), (272, second_at));
    c.b.resize(0x2000, 0);
    c.set(H_N_ENTRIES, 4);
    c.set(H_ENTRY_ARRAY_OFFSET, first);
    let (_t, f) = c.write();
    let walked: Vec<u64> = f.all_entries_rev().collect::<Result<_>>().expect("walk");
    assert_eq!(walked, vec![0x1018, 0x1010, 0x1008, 0x1000]);
    let mut cursor = None;
    assert_eq!(
        f.entries_since(&mut cursor, 1).expect("forward"),
        vec![0x1008, 0x1010, 0x1018]
    );
}

/// A compact file's entries list 4-byte items, and its DATA payloads
/// start after a 72-byte header.
#[test]
fn a_compact_file_reads_its_entries_and_payloads() {
    let mut c = Crafted::new();
    set_incompatible(&mut c, INCOMPAT_COMPACT);
    c.hash_table(1);
    let payload = b"MESSAGE=compact";
    let mut body = hash::jenkins64(payload).to_le_bytes().to_vec();
    body.resize(
        usize::try_from(DATA_HEADER_COMPACT - OBJECT_HEADER).expect("small"),
        0,
    );
    body.extend_from_slice(payload);
    let d = c.object(OBJECT_DATA, 0, &body);
    let mut entry = vec![0u8; 48];
    entry[0..8].copy_from_slice(&9u64.to_le_bytes()); // seqnum
    for item in [d, 0x1234_5678] {
        entry.extend_from_slice(&u32::try_from(item).expect("small").to_le_bytes());
    }
    let e = c.object(OBJECT_ENTRY, 0, &entry);
    // An object after the entry, so the part item below stays inside
    // the arena and meets the entry's own rule, not the object's.
    c.object(OBJECT_DATA, 0, &[0; 16]);
    let (_t, f) = c.write();
    assert!(f.header.compact());
    let got = f.entry(e).expect("entry");
    assert_eq!((got.seqnum, got.items), (9, vec![d, 0x1234_5678]));
    assert_eq!(f.data_payload(d).expect("payload"), payload);
    // A compact entry's size is checked in 4-byte items: one more
    // byte is a part item.
    let mut bad = Crafted { b: c.b.clone() };
    bad.set(e + O_SIZE, bad.get(e + O_SIZE) + 1);
    let (_t, f) = bad.write();
    assert_corrupt_entry(&f.entry(e).expect_err("a part item"), "has a bad size");
}

/// A keyed file hashes with siphash24 keyed by its file id, and its
/// lookups find what is stored under that hash.
#[test]
fn a_keyed_file_hashes_with_its_file_id() {
    let mut c = Crafted::new();
    set_incompatible(&mut c, INCOMPAT_KEYED_HASH);
    let file_id: [u8; 16] = std::array::from_fn(|i| u8::try_from(i).expect("small"));
    c.b[24..40].copy_from_slice(&file_id);
    c.hash_table(5);
    let payload = b"MESSAGE=keyed";
    let d = c.data_raw(0, payload, hash::keyed(&file_id, payload));
    let (_t, f) = c.write();
    assert!(f.header.keyed());
    assert_eq!(f.hash(payload), hash::keyed(&file_id, payload));
    assert_ne!(f.hash(payload), hash::jenkins64(payload));
    assert_eq!(
        f.find_data(payload).expect("lookup").map(|r| r.offset),
        Some(d)
    );
}

/// The header fields read as journal-def.h lays them out.
#[test]
fn the_header_fields_are_read() {
    let (mut c, l) = journal(2);
    c.b[16] = STATE_ARCHIVED;
    c.b[24..40].copy_from_slice(&[0xab; 16]);
    c.b[72..88].copy_from_slice(&[0xcd; 16]);
    let (_t, f) = c.write();
    let header = &f.header;
    assert!(header.archived() && !header.compact() && !header.keyed());
    assert_eq!(hex_id(&header.file_id), "ab".repeat(16));
    assert_eq!(header.seqnum_id, [0xcd; 16]);
    assert_eq!(header.size, 272);
    assert_eq!(header.n_entries, 2);
    assert_eq!(header.entry_array_offset, l.main_array);
    let entry = f.entry(l.entries[1]).expect("entry");
    assert_eq!(
        (
            entry.realtime,
            entry.monotonic,
            entry.boot_id,
            entry.xor_hash
        ),
        (1_000_002, 2, [7; 16], 0)
    );
    assert_eq!(f.metadata().expect("fstat").len(), c.b.len() as u64);
    let (_t, f) = journal(1).0.write();
    assert!(!f.header.archived());
}

/// The header fields the boot table reads (journal-def.h `struct
/// Header`): `tail_entry_offset` only from a header that holds it
/// (`JOURNAL_HEADER_CONTAINS`, journal-file.h v255: `header_size` at
/// least its end, 272).
#[test]
fn the_tail_header_fields_are_read() {
    let (mut c, _l) = journal(1);
    c.b[8..12].copy_from_slice(&COMPATIBLE_TAIL_ENTRY_BOOT_ID.to_le_bytes());
    c.b[40..56].copy_from_slice(&[0x4d; 16]);
    c.b[56..72].copy_from_slice(&[0xb0; 16]);
    c.set(136, 0x1111);
    c.set(192, 0x2222);
    c.set(200, 0x3333);
    c.set(264, 0x4444);
    let (_t, f) = c.write();
    let h = &f.header;
    assert_eq!(h.compatible, COMPATIBLE_TAIL_ENTRY_BOOT_ID);
    assert_eq!(
        (h.machine_id, h.tail_entry_boot_id),
        ([0x4d; 16], [0xb0; 16])
    );
    assert_eq!(
        (
            h.tail_object_offset,
            h.tail_entry_realtime,
            h.tail_entry_monotonic
        ),
        (0x1111, 0x2222, 0x3333)
    );
    assert_eq!(h.tail_entry_offset, Some(0x4444));
    c.set(88, 271);
    let (_t, f) = c.write();
    assert_eq!(f.header.tail_entry_offset, None);
}

/// A header read short of 272 bytes (the file was growing: journald's
/// header write not yet whole) has no `tail_entry_offset`, even when its
/// size says it holds one: the bytes at 264 weren't read.
#[test]
fn a_header_read_short_has_no_tail_entry_offset() {
    let (mut c, _l) = journal(1);
    c.set(264, 0x1234);
    let (_t, f) = c.write();
    let mut buf = [0u8; 272];
    buf.copy_from_slice(&c.b[..272]);
    let len = c.b.len() as u64;
    let whole = f.parse_header(&buf, 272, len).expect("parses");
    assert_eq!(whole.tail_entry_offset, Some(0x1234));
    let short = f.parse_header(&buf, 240, len).expect("parses");
    assert_eq!(short.tail_entry_offset, None);
    assert_eq!(short.n_entries, whole.n_entries);
    assert!(f.parse_header(&buf, 207, len).is_err(), "too short");
}

/// One crafted file for the tail rule: entries of boots 0xa then 0xb
/// (monotonic 10 and 20, realtime 100 and 200), the header's
/// `tail_entry_*` fields naming a third, made-up tail (boot 0xc,
/// monotonic 30, realtime 300), machine 0x4d. Returns the file's bytes
/// and its entries.
fn tail_file() -> (Crafted, Vec<u64>) {
    let (mut c, entries) = journal_of(&[&[], &[]]);
    for (&e, (boot, mono, real)) in entries.iter().zip([(0xa, 10, 100), (0xb, 20, 200)]) {
        c.set(e + 24, real);
        c.set(e + 32, mono);
        c.b[at(e + 40)..at(e + 56)].copy_from_slice(&[boot; 16]);
    }
    c.b[40..56].copy_from_slice(&[0x4d; 16]);
    c.b[56..72].copy_from_slice(&[0xc; 16]);
    c.set(192, 300);
    c.set(200, 30);
    (c, entries)
}

fn at(v: u64) -> usize {
    usize::try_from(v).expect("small")
}

/// The main list's newest entry, as the page reads it (`walk::lasts`).
fn last_of(f: &JournalFile) -> Option<(u64, Entry)> {
    let off = f.all_entries_rev().next()?.expect("reads");
    Some((off, f.entry(off).expect("entry")))
}

fn tail(boot: u8, monotonic: u64, realtime: u64) -> Tail {
    Tail {
        boot_id: [boot; 16],
        monotonic,
        realtime,
        machine_id: [0x4d; 16],
    }
}

/// sd-journal.c v255/v259 `journal_file_read_tail_timestamp`: the
/// entry `tail_entry_offset` names, with the header's machine id.
/// Read again when it isn't the main list's newest; reused, with no
/// pread, when it is.
#[test]
fn the_tail_is_the_entry_the_header_names() {
    let (mut c, e) = tail_file();
    c.set(264, e[1]);
    let t = c.file();
    let opener = Opener::default();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    let last = last_of(&f);
    let before = opener.counts().preads;
    assert_eq!(f.tail(last.as_ref()), Some(tail(0xb, 20, 200)));
    assert_eq!(opener.counts().preads, before, "reused, not read again");
    c.set(264, e[0]);
    let t = c.file();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    let last = last_of(&f);
    let before = opener.counts().preads;
    assert_eq!(f.tail(last.as_ref()), Some(tail(0xa, 10, 100)));
    assert_eq!(opener.counts().preads, before + 1, "one entry read");
}

/// No tail entry (a header field of zero, as an empty file has, or
/// as every crafted file has unless set): the file isn't in the table
/// (`-ENODATA`).
#[test]
fn a_zero_tail_offset_has_no_tail() {
    let (c, _e) = tail_file();
    let (_t, f) = c.clone().write();
    assert_eq!(f.tail(last_of(&f).as_ref()), None);
    let mut old = c;
    old.set(88, 256);
    let (_t, f) = old.write();
    assert_eq!(f.tail(last_of(&f).as_ref()), None);
}

/// A header without `tail_entry_offset` (journald before 254) names
/// the tail object instead (`tail_object_offset`), used when it is an
/// entry.
#[test]
fn an_old_header_reads_the_tail_object() {
    let (mut c, e) = tail_file();
    c.set(88, 256);
    c.set(264, e[1]); // not in a 256-byte header: ignored
    c.set(136, e[0]);
    let (_t, f) = c.write();
    assert_eq!(f.tail(last_of(&f).as_ref()), Some(tail(0xa, 10, 100)));
}

/// A tail that isn't an entry: an archived file whose header has
/// `HEADER_COMPATIBLE_TAIL_ENTRY_BOOT_ID` gives the header's
/// `tail_entry_*`; any other file, the main list's newest entry
/// (`journal_file_next_entry(f, 0, DIRECTION_UP)`).
#[test]
fn a_tail_that_is_not_an_entry_falls_back() {
    let (mut c, e) = tail_file();
    let main = c.get(H_ENTRY_ARRAY_OFFSET);
    c.set(264, main);
    let (_t, f) = c.clone().write();
    assert_eq!(f.tail(last_of(&f).as_ref()), Some(tail(0xb, 20, 200)));
    c.b[8..12].copy_from_slice(&COMPATIBLE_TAIL_ENTRY_BOOT_ID.to_le_bytes());
    let (_t, f) = c.clone().write();
    assert_eq!(
        f.tail(last_of(&f).as_ref()),
        Some(tail(0xb, 20, 200)),
        "online"
    );
    c.b[16] = STATE_ARCHIVED;
    let (_t, f) = c.clone().write();
    assert_eq!(f.tail(last_of(&f).as_ref()), Some(tail(0xc, 30, 300)));
    c.b[8..12].copy_from_slice(&0u32.to_le_bytes());
    let (_t, f) = c.clone().write();
    assert_eq!(
        f.tail(last_of(&f).as_ref()),
        Some(tail(0xb, 20, 200)),
        "no flag"
    );
    // The main list's newest unreadable: no tail (the walk's error).
    assert_eq!(f.tail(None), None);
    c.set(264, e[1] + 8);
    let (_t, f) = c.write();
    assert_eq!(
        f.tail(last_of(&f).as_ref()),
        Some(tail(0xb, 20, 200)),
        "not an object"
    );
}

/// A tail whose monotonic time is ahead of its realtime is refused
/// (`mo > rt`, "that's weird"); equal ones are used.
#[test]
fn a_tail_ahead_of_its_realtime_is_refused() {
    let (mut c, e) = tail_file();
    c.set(264, e[1]);
    c.set(e[1] + 32, 201);
    let (_t, f) = c.clone().write();
    assert_eq!(f.tail(last_of(&f).as_ref()), None);
    c.set(e[1] + 32, 200);
    let (_t, f) = c.write();
    assert_eq!(f.tail(last_of(&f).as_ref()), Some(tail(0xb, 200, 200)));
}

/// `_MACHINE_ID=` and `id`, as journald writes the field.
fn machine_field(id: &str) -> Vec<u8> {
    format!("_MACHINE_ID={id}").into_bytes()
}

/// `tail_file` whose header names as its tail an entry outside the
/// main list (seqnum 3), listing the DATA objects `items` appends.
fn named_tail(items: impl FnOnce(&mut Crafted) -> Vec<u64>) -> Crafted {
    let (mut c, _e) = tail_file();
    let items = items(&mut c);
    let e = c.entry(3, &items);
    c.set(264, e);
    c
}

/// The machine id `c`'s tail names, read as 26.04 reads it; `None`
/// keeps the header's.
fn entry_machine(c: &mut Crafted) -> Option<[u8; 16]> {
    let (_t, f) = c.write();
    f.tail_machine_id(last_of(&f).as_ref())
}

/// systemd v259.9 (v259-stable commit 2d8b0b6a0aaf, from upstream
/// ae940730c6f2, issue #34169): the tail entry's `_MACHINE_ID=` names
/// the machine, its digits in either case, read item by item, one
/// pread each, up to it; the entry is read again when it isn't `last`.
/// `tail` keeps the header's (24.04's 255.4).
#[test]
fn the_tail_entrys_machine_id_names_the_machine() {
    // A long payload is read only as far as a machine id's field: one
    // pread, as for a short one.
    let long = [&b"MESSAGE="[..], &[b'm'; 500]].concat();
    let mut c = named_tail(|c| {
        vec![
            c.data(&long),
            c.data(b"X=1"),
            c.data(&machine_field(&"aB".repeat(16))),
            c.data(b"Y=1"),
        ]
    });
    let t = c.file();
    let opener = Opener::default();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    let last = last_of(&f);
    let before = opener.counts().preads;
    assert_eq!(
        f.tail(last.as_ref()).map(|t| t.machine_id),
        Some([0x4d; 16])
    );
    assert_eq!(opener.counts().preads, before + 1, "the entry");
    assert_eq!(f.tail_machine_id(last.as_ref()), Some([0xab; 16]));
    assert_eq!(
        opener.counts().preads,
        before + 2 + 3,
        "the entry again and three items"
    );
    // The tail as the page read it: no entry read.
    let named = c.get(264);
    let tail = (named, f.entry(named).expect("entry"));
    let before = opener.counts().preads;
    assert_eq!(f.tail_machine_id(Some(&tail)), Some([0xab; 16]));
    assert_eq!(opener.counts().preads, before + 3, "three items");
}

/// With no `_MACHINE_ID=` item the header's machine id stays ("the
/// entry lacks the `_MACHINE_ID=` field (older journals), fall back to
/// the header's `machine_id`"), after a read of every item.
#[test]
fn a_tail_entry_without_a_machine_id_keeps_the_headers() {
    let mut c = named_tail(|c| vec![c.data(b"MESSAGE=m"), c.data(b"X=1")]);
    let t = c.file();
    let opener = Opener::default();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    let last = last_of(&f);
    let before = opener.counts().preads;
    assert_eq!(f.tail_machine_id(last.as_ref()), None);
    assert_eq!(opener.counts().preads, before + 3, "the entry, two items");
    let mut none = named_tail(|_| vec![]);
    assert_eq!(entry_machine(&mut none), None);
}

/// The first `_MACHINE_ID=` item decides: one whose value isn't 32
/// characters (`-EBADMSG`), isn't hex or is all zero
/// (`id128_from_string_nonzero`) leaves the header's machine id, and a
/// later valid one isn't read. A field whose name only starts so isn't
/// one.
#[test]
fn the_first_machine_id_item_decides() {
    let valid = machine_field(&"11".repeat(16));
    for (first, want) in [
        (machine_field(&"22".repeat(15)), None),
        (machine_field(&"22".repeat(17)), None),
        (machine_field(""), None),
        (machine_field(&"2g".repeat(16)), None),
        (machine_field(&"00".repeat(16)), None),
        (b"_MACHINE_IDX=1".to_vec(), Some([0x11; 16])),
        (b"_MACHINE_I=1".to_vec(), Some([0x11; 16])),
        (machine_field(&"22".repeat(16)), Some([0x22; 16])),
    ] {
        let mut c = named_tail(|c| vec![c.data(&first), c.data(&valid)]);
        assert_eq!(
            entry_machine(&mut c),
            want,
            "{}",
            String::from_utf8_lossy(&first)
        );
    }
}

/// An item systemd can't read as a DATA object (`-EBADMSG`,
/// `-EADDRNOTAVAIL`: another object's type, an unaligned or a zero
/// offset, a bad size, a corrupt payload) is passed over
/// ("data object is bad, skipping over it").
#[test]
fn an_unreadable_item_is_passed_over() {
    let valid = machine_field(&"11".repeat(16));
    let mut c = named_tail(|c| {
        let bad_size = c.data(&machine_field(&"22".repeat(16)));
        c.set(bad_size + O_SIZE, 8);
        // An object, but shorter than a DATA object's header.
        let short = c.data(&machine_field(&"22".repeat(16)));
        c.set(short + O_SIZE, 40);
        let mut lz4 = 1000u64.to_le_bytes().to_vec();
        lz4.extend_from_slice(&[0xff; 8]);
        let bad_lz4 = c.data_raw(COMPRESSED_LZ4, &lz4, 1);
        // Too short for lz4's size prefix: corrupt, not over a limit.
        let cut_lz4 = c.data_raw(COMPRESSED_LZ4, &[1, 2, 3, 4], 2);
        let array = c.get(H_ENTRY_ARRAY_OFFSET);
        vec![
            array,
            0,
            0x111,
            bad_size,
            short,
            bad_lz4,
            cut_lz4,
            c.data(&valid),
        ]
    });
    assert_eq!(entry_machine(&mut c), Some([0x11; 16]));
    // The tail's only `_MACHINE_ID=` unreadable: the header's.
    let mut c = named_tail(|c| {
        let bad = c.data(&machine_field(&"22".repeat(16)));
        c.b[at(bad)] = OBJECT_ENTRY;
        vec![bad]
    });
    assert_eq!(entry_machine(&mut c), None);
}

/// A read the system refuses (`Io`) ends the search: the header's
/// machine id, though a later item names another. A file cut short
/// after it was opened stands in for a system error here; systemd
/// itself sees that cut (`-EADDRNOTAVAIL`) and passes the item over,
/// a departure `entry_machine_id` lists.
#[test]
fn a_refused_read_ends_the_search() {
    let mut c = named_tail(|c| {
        let valid = c.data(&machine_field(&"11".repeat(16)));
        vec![valid, valid]
    });
    // The first item, after the entry: cut off below.
    let cut = c.data(&machine_field(&"22".repeat(16)));
    c.set(c.get(264) + E_ITEMS, cut);
    let (t, f) = c.write();
    // Read before the cut, as the page reads its newest entry first.
    let named = c.get(264);
    let last = Some((named, f.entry(named).expect("entry")));
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(cut + 8)
        .expect("truncate");
    assert_eq!(f.tail_machine_id(last.as_ref()), None);
}

/// An item past the arena as the file was opened, whose DATA object
/// was appended since (a corrupt forward item in a growing file): the
/// first read gets only the object's header, and the rest of what the
/// field needs is read before the payload is looked at, not sliced
/// out of bytes that were never read.
#[test]
fn an_item_appended_after_open_is_read_whole() {
    let mut c = named_tail(|_| vec![0]);
    let later = c.b.len() as u64;
    c.set(c.get(264) + E_ITEMS, later);
    let t = c.file();
    let f = JournalFile::open(t.path()).expect("opens");
    let last = last_of(&f);
    c.data(&machine_field(&"11".repeat(16)));
    c.set(H_ARENA_SIZE, c.b.len() as u64 - 272);
    std::fs::write(t.path(), &c.b).expect("grow");
    assert_eq!(f.tail_machine_id(last.as_ref()), Some([0x11; 16]));
}

/// A compressed `_MACHINE_ID=` is decoded (systemd's
/// `decompress_startswith`). One that would decode past the field's
/// 44 bytes is passed over: stored longer than that, unread (journald
/// stores a payload compressed only when that makes it shorter);
/// stored shorter, by the bounded decode. systemd would stop at such
/// a malformed `_MACHINE_ID=` with the header's id, a departure
/// `entry_machine_id` lists.
#[test]
fn a_compressed_machine_id_is_decoded() {
    let lz4_of = |payload: &[u8]| {
        let mut stored = (payload.len() as u64).to_le_bytes().to_vec();
        stored.extend_from_slice(&lz4_flex::block::compress(payload));
        stored
    };
    let lz4 = lz4_of(&machine_field(&"ab".repeat(16)));
    assert!(lz4.len() <= 44, "{}", lz4.len());
    let mut c = named_tail(|c| vec![c.data_raw(COMPRESSED_LZ4, &lz4, 1)]);
    assert_eq!(entry_machine(&mut c), Some([0xab; 16]));
    // Decoded but short: the first `_MACHINE_ID=`, invalid.
    let short = lz4_of(&machine_field(&"ab".repeat(15)));
    let mut c = named_tail(|c| {
        vec![
            c.data_raw(COMPRESSED_LZ4, &short, 1),
            c.data_raw(COMPRESSED_LZ4, &lz4, 2),
        ]
    });
    assert_eq!(entry_machine(&mut c), None);
    // Stored in exactly 44 bytes: decoded. An id whose first `k` digits
    // vary compresses less the larger `k`; one of them stores in 44.
    let exact = (0..=32)
        .map(|k: usize| {
            let id: String = "3f8c1e9a5b07d264e1c3a9f05b7d82e6"[..k]
                .chars()
                .chain(std::iter::repeat_n('a', 32 - k))
                .collect();
            (id.clone(), lz4_of(&machine_field(&id)))
        })
        .find(|(_, stored)| stored.len() == 44);
    let (id, stored) = exact.expect("an id stored in 44 bytes");
    let mut c = named_tail(|c| vec![c.data_raw(COMPRESSED_LZ4, &stored, 4)]);
    let mut want = [0u8; 16];
    hex::decode_to_slice(&id, &mut want).expect("hex");
    assert_eq!(entry_machine(&mut c), Some(want));
    // Stored longer than 44 bytes: not read further.
    let noise: Vec<u8> = (0u8..60).map(|i| b'0' + i.wrapping_mul(37) % 75).collect();
    let big = lz4_of(&[&machine_field(&"22".repeat(16))[..], &noise].concat());
    assert!(big.len() > 44, "{}", big.len());
    // Stored in 44 bytes or fewer, decoding to more.
    let long = lz4_of(&[&machine_field(&"22".repeat(16))[..], &[b'2'; 100]].concat());
    assert!(long.len() <= 44, "{}", long.len());
    let mut c = named_tail(|c| {
        vec![
            c.data_raw(COMPRESSED_LZ4, &big, 1),
            c.data_raw(COMPRESSED_LZ4, &long, 2),
            c.data_raw(COMPRESSED_LZ4, &lz4, 3),
        ]
    });
    assert_eq!(entry_machine(&mut c), Some([0xab; 16]));
}

/// The machine id comes from whichever entry gave the tail's times:
/// the main list's newest when the header's tail isn't an entry; none
/// (the header's) when an archived file's header gave them ("header-only
/// fallback for archived files"), or there is no tail.
#[test]
fn the_machine_id_comes_from_the_entry_that_gave_the_times() {
    let named = machine_field(&"11".repeat(16));
    let (mut c, _e) = journal_of(&[&[], &[&named]]);
    c.b[40..56].copy_from_slice(&[0x4d; 16]);
    c.b[56..72].copy_from_slice(&[0xc; 16]);
    c.set(192, 3_000_000);
    c.set(200, 30);
    assert_eq!(entry_machine(&mut c), None, "no tail");
    let main = c.get(H_ENTRY_ARRAY_OFFSET);
    c.set(264, main);
    assert_eq!(entry_machine(&mut c), Some([0x11; 16]), "the newest");
    c.b[8..12].copy_from_slice(&COMPATIBLE_TAIL_ENTRY_BOOT_ID.to_le_bytes());
    c.b[16] = STATE_ARCHIVED;
    assert_eq!(entry_machine(&mut c), None, "the header's");
}

/// In a compact file (journald 252 and later: 4-byte items, 72-byte
/// DATA headers) the field is found the same way.
#[test]
fn a_compact_files_tail_names_its_machine() {
    let mut c = Crafted::new();
    set_incompatible(&mut c, INCOMPAT_COMPACT);
    let data = |c: &mut Crafted, payload: &[u8]| {
        let mut body =
            vec![0u8; usize::try_from(DATA_HEADER_COMPACT - OBJECT_HEADER).expect("small")];
        body.extend_from_slice(payload);
        c.object(OBJECT_DATA, 0, &body)
    };
    let other = data(&mut c, b"X=1");
    let named = data(&mut c, &machine_field(&"11".repeat(16)));
    let mut entry = vec![0u8; 48];
    entry[0..8].copy_from_slice(&9u64.to_le_bytes()); // seqnum
    for item in [other, named] {
        entry.extend_from_slice(&u32::try_from(item).expect("small").to_le_bytes());
    }
    let e = c.object(OBJECT_ENTRY, 0, &entry);
    c.set(264, e);
    let (_t, f) = c.write();
    assert!(f.header.compact());
    assert_eq!(f.tail_machine_id(None), Some([0x11; 16]));
}

/// A journal of three entries, the first of boot 0xa, the others of
/// boot 0xb, with `_BOOT_ID=` fields; a field table of `buckets` and
/// the `_BOOT_ID` FIELD object listing both values. Returns the bytes,
/// the two DATA objects (oldest first) and the FIELD object.
fn boot_field_file(buckets: u64) -> (Crafted, [u64; 2], u64) {
    let boot_a = format!("_BOOT_ID={}", "0a".repeat(16));
    let boot_b = format!("_BOOT_ID={}", "0b".repeat(16));
    let (a, b) = (boot_a.as_bytes(), boot_b.as_bytes());
    let (mut crafted, _e) = journal_of(&[&[a], &[b], &[b]]);
    let written = crafted.file();
    let file = JournalFile::open(written.path()).expect("opens");
    let find = |p: &[u8]| file.find_data(p).expect("lookup").expect("found");
    let data = [find(a).offset, find(b).offset];
    crafted.field_table(buckets);
    let field = crafted.field(b"_BOOT_ID", &data);
    (crafted, data, field)
}

/// `_BOOT_ID`'s values as sd-journal enumerates them
/// (`sd_journal_enumerate_unique`): the field table's bucket, the
/// FIELD object, then its DATA objects by `next_field_offset`, newest
/// first. One pread each for the bucket, the FIELD object and each
/// DATA object (its payload in the same read).
#[test]
fn a_fields_values_are_its_data_objects_newest_first() {
    let (mut c, data, _field) = boot_field_file(3);
    let t = c.file();
    let opener = Opener::default();
    let f = JournalFile::open_with(t.path(), &opener).expect("opens");
    let before = opener.counts().preads;
    let values = f.field_values(b"_BOOT_ID", 64).expect("reads");
    assert_eq!(opener.counts().preads - before, 4);
    let got: Vec<(u64, String)> = values
        .iter()
        .map(|(d, p)| (d.offset, String::from_utf8_lossy(p).into_owned()))
        .collect();
    let want = |d: u64, b: &str| (d, format!("_BOOT_ID={}", b.repeat(16)));
    assert_eq!(got, [want(data[1], "0b"), want(data[0], "0a")]);
    assert_eq!(values[0].0.n_entries, 2);
    // Values over the bound are left out.
    assert!(f.field_values(b"_BOOT_ID", 40).expect("reads").is_empty());
    assert!(f.field_values(b"_PID", 64).expect("reads").is_empty());
    let (_t, plain) = journal(1).0.write();
    assert!(
        plain
            .field_values(b"_BOOT_ID", 64)
            .expect("reads")
            .is_empty()
    );
}

/// A field's values are walked up to a bound: past it the lookup is
/// refused (the caller then seeks as journalctl does), so a crafted list
/// of millions of values isn't read and held. Values left out for their
/// length count too: each is a read.
#[test]
fn a_fields_values_past_the_bound_refuse_the_lookup() {
    let (mut c, _data, _field) = boot_field_file(3);
    let (_t, f) = c.write();
    assert_eq!(
        f.field_values_within(b"_BOOT_ID", 64, 2)
            .expect("reads")
            .len(),
        2
    );
    let err = f
        .field_values_within(b"_BOOT_ID", 64, 1)
        .expect_err("past the bound");
    assert!(err.to_string().contains("more than 1 values"), "{err}");
    assert!(f.field_values_within(b"_BOOT_ID", 40, 1).is_err());
}

/// Another FIELD object in the same bucket is passed over by its hash
/// and name (`journal_file_find_field_object_with_hash`).
#[test]
fn a_field_is_found_past_another_in_its_bucket() {
    let (mut c, data, _field) = boot_field_file(1);
    c.field(b"_COMM", &[]);
    let (_t, f) = c.write();
    assert_eq!(f.field_values(b"_BOOT_ID", 64).expect("reads").len(), 2);
    assert!(f.field_values(b"_COMM", 64).expect("reads").is_empty());
    let (mut c, _d, _f) = boot_field_file(1);
    let other = c.field(b"_BOOT_IX", &[data[0]]);
    let (_t, f) = c.write();
    assert_eq!(f.field_values(b"_BOOT_IX", 64).expect("reads").len(), 1);
    c.set(other + 16, 1); // its stored hash
    let (_t, f) = c.write();
    assert!(f.field_values(b"_BOOT_IX", 64).expect("reads").is_empty());
}

/// The field is found through its own bucket whatever the table's
/// size (`hash % buckets`, each bucket 16 bytes).
#[test]
fn a_field_is_found_in_its_bucket_at_any_table_size() {
    for buckets in 1..=8 {
        let (mut c, _data, _field) = boot_field_file(buckets);
        let (_t, f) = c.write();
        let values = f.field_values(b"_BOOT_ID", 64).expect("reads");
        assert_eq!(values.len(), 2, "{buckets} buckets");
    }
}

/// A value longer than one read (`READ_GUESS`) is read whole after its
/// head; one over `max` is left out.
#[test]
fn a_long_value_is_read_whole_or_left_out() {
    let mut long = b"BIG=".to_vec();
    long.extend_from_slice(&[b'v'; 2000]);
    let (mut c, _e) = journal_of(&[&[&long]]);
    let t = c.file();
    let d = JournalFile::open(t.path())
        .expect("opens")
        .find_data(&long)
        .expect("lookup")
        .expect("found")
        .offset;
    c.field_table(3);
    c.field(b"BIG", &[d]);
    let (_t, f) = c.write();
    let values = f.field_values(b"BIG", 4096).expect("reads");
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].1, long);
    assert!(f.field_values(b"BIG", 100).expect("reads").is_empty());
    // A value that fails to decode for another reason than its length
    // is an error, not left out: marked xz, its bytes aren't xz.
    c.b[usize::try_from(d).expect("small") + 1] = COMPRESSED_XZ;
    let (_t, f) = c.write();
    assert!(f.field_values(b"BIG", 4096).is_err());
}

/// A list whose next DATA object isn't older (lower) than the last, as
/// journald's prepending makes it, is corrupt: it would loop.
#[test]
fn a_field_list_that_does_not_go_back_is_corrupt() {
    let (mut c, data, _field) = boot_field_file(3);
    c.set(data[0] + D_NEXT_FIELD, data[0]);
    let (_t, f) = c.clone().write();
    let err = f.field_values(b"_BOOT_ID", 64).expect_err("a loop");
    assert!(err.to_string().contains("field list"), "{err}");
    c.set(data[0] + D_NEXT_FIELD, data[1]);
    let (_t, f) = c.write();
    let err = f.field_values(b"_BOOT_ID", 64).expect_err("a loop");
    assert!(err.to_string().contains("field list"), "{err}");
    let (mut c, _data, field) = boot_field_file(3);
    c.set(field + F_HEAD_DATA, field);
    let (_t, f) = c.write();
    assert!(
        f.field_values(b"_BOOT_ID", 64).is_err(),
        "not a DATA object"
    );
}

/// A field table sd-journal would refuse (not whole items, outside the
/// arena) refuses the lookup.
#[test]
fn a_bad_field_table_refuses_the_lookup() {
    let (mut c, _data, _field) = boot_field_file(3);
    c.set(H_FIELD_TABLE_SIZE, 47);
    let (_t, f) = c.write();
    let err = f.field_values(b"_BOOT_ID", 64).expect_err("refused");
    assert!(err.to_string().contains("bad field hash table"), "{err}");
}

/// The header is read again on `refresh`: journald links entries in
/// while the file is open.
#[test]
fn refresh_reads_the_header_again() {
    let (mut c, _l) = journal(2);
    let (t, mut f) = c.write();
    c.set(H_N_ENTRIES, 1);
    std::fs::write(t.path(), &c.b).expect("rewrite");
    assert_eq!(f.header.n_entries, 2);
    f.refresh().expect("refresh");
    assert_eq!(f.header.n_entries, 1);
}

/// A file that isn't there is an I/O error naming it, with the
/// system's error as the source.
#[test]
fn a_missing_file_is_an_io_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("system.journal");
    let err = JournalFile::open(&path).expect_err("missing");
    assert_eq!(err.path(), Some(path.as_path()));
    let ReadErrorKind::Io { context, source } = err.kind() else {
        panic!("not an I/O error: {err}");
    };
    assert_eq!(context, "open");
    assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn a_file_without_the_signature_is_refused() {
    let mut c = Crafted::new();
    c.b[0] = b'X';
    let tmp = c.file();
    let err = JournalFile::open(tmp.path()).expect_err("refused");
    assert!(err.to_string().ends_with(": not a journal file"), "{err}");
}

#[test]
fn a_header_size_past_the_file_or_too_small_is_refused() {
    for size in [207, 4096] {
        let mut c = Crafted::new();
        c.set(88, size);
        let tmp = c.file();
        let err = JournalFile::open(tmp.path()).expect_err("refused");
        assert!(err.to_string().ends_with(": bad header size"), "{err}");
    }
}

/// An object of another type, or not 8-byte aligned, is refused.
#[test]
fn an_object_of_the_wrong_type_or_unaligned_is_refused() {
    let (mut c, l) = journal(2);
    let (_t, f) = c.write();
    let err = f.data_payload(l.entries[0]).expect_err("an entry");
    assert!(err.to_string().contains("is type 3, wanted 1"), "{err}");
    let err = f.entry(l.entries[0] + 4).expect_err("unaligned");
    assert!(err.to_string().contains("unaligned object"), "{err}");
}

/// Reading spends the whole object and what it decoded; a read whose
/// object is larger than what is left is over the limit, and spends
/// all of it.
#[test]
fn a_payload_read_spends_its_object() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"MESSAGE=hello");
    let (_t, f) = c.write();
    let size = 64 + 13;
    let mut left = 1000;
    assert_eq!(
        f.data_payload_spending(d, &mut left).expect("read"),
        b"MESSAGE=hello"
    );
    assert_eq!(left, 1000 - size);
    let mut left = size;
    assert!(f.data_payload_spending(d, &mut left).is_ok());
    assert_eq!(left, 0);
    let mut left = 20;
    let err = f.data_payload_spending(d, &mut left).expect_err("over");
    let ReadErrorKind::OverLimit { context, over } = err.kind() else {
        panic!("not over: {err}");
    };
    assert_eq!(
        (context.as_str(), over.limit),
        (format!("data {d:#x}").as_str(), 20)
    );
    assert_eq!(left, 0);
    // A read that fails is corruption, and spends what it read.
    let mut bad = Crafted { b: c.b.clone() };
    bad.b[usize::try_from(d).expect("small") + 1] = COMPRESSED_XZ;
    let (_t, f) = bad.write();
    let mut left = 1000;
    let err = f.data_payload_spending(d, &mut left).expect_err("bad");
    assert!(!err.is_over_limit(), "{err}");
    assert_eq!(left, 1000 - size);
}

/// A payload's errors say where they were met: the object, then the
/// codec.
#[test]
fn a_payload_error_names_its_object_and_codec() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let lz4 = c.data_raw(COMPRESSED_LZ4, b"short", 0);
    let mut over = (100u64).to_le_bytes().to_vec();
    over.extend_from_slice(&lz4_flex::block::compress(&[b'x'; 100]));
    let big = c.data_raw(COMPRESSED_LZ4, &over, 0);
    let (_t, f) = c.write();
    let err = f.data_payload(lz4).expect_err("short");
    assert!(
        err.to_string()
            .ends_with(&format!(": data {lz4:#x}: short lz4 payload")),
        "{err}"
    );
    let err = f.data_payload_within(big, 50).expect_err("over");
    assert!(
        err.to_string().ends_with(&format!(
            ": data {big:#x}: lz4: payload over its limit of 50 bytes"
        )),
        "{err}"
    );
}

/// A stored payload over the limit is refused by the codec too, for
/// callers that don't check first.
#[test]
fn a_stored_payload_over_the_limit_is_refused() {
    let err = decompress_within(0, b"abcdef".to_vec(), 5, &mut 0).expect_err("over");
    assert_eq!(err.to_string(), "payload over its limit of 5 bytes");
    assert_eq!(
        decompress_within(0, b"abcde".to_vec(), 5, &mut 0).expect("fits"),
        b"abcde"
    );
}

/// A decoder's output is counted as it arrives, and read no further
/// than one byte past the limit.
#[test]
fn read_counted_counts_and_stops_past_the_limit() {
    let data = vec![7u8; 200 * 1024];
    let mut cost = 3;
    let out = read_counted(&mut data.as_slice(), 100 * 1024, &mut cost).expect("read");
    assert_eq!(out.len(), 100 * 1024 + 1);
    assert_eq!(cost, 3 + 100 * 1024 + 1);
    let mut cost = 0;
    let out = read_counted(&mut &data[..10], 100, &mut cost).expect("read");
    assert_eq!((out.len(), cost), (10, 10));
}

// Boundaries and constants (new in the crate; found by cargo-mutants).

/// The format's values, as journal-def.h has them.
#[test]
fn the_format_constants_are_journal_defs() {
    assert_eq!(
        [
            INCOMPAT_XZ,
            INCOMPAT_LZ4,
            INCOMPAT_KEYED_HASH,
            INCOMPAT_ZSTD,
            INCOMPAT_COMPACT
        ],
        [1, 2, 4, 8, 16]
    );
    assert_eq!(INCOMPAT_KNOWN, 0x1f);
    assert_eq!([COMPRESSED_XZ, COMPRESSED_LZ4, COMPRESSED_ZSTD], [1, 2, 4]);
    assert_eq!(DATA_SIZE_MAX, 768 << 20);
    assert_eq!(ENTRY_SIZE_MAX, 770 << 20);
}

/// A file with every known incompatible flag opens.
#[test]
fn every_known_incompatible_flag_opens() {
    for flags in [0, 1, 2, 4, 8, 16, 0x1f] {
        let mut c = Crafted::new();
        set_incompatible(&mut c, flags);
        let (_t, f) = c.write();
        assert_eq!(f.header.incompatible, flags);
    }
}

/// A data object larger than `DATA_SIZE_MAX` is corruption, refused by
/// its size before anything is read, even inside a file large enough
/// to hold it (a sparse one here).
#[test]
fn a_data_object_over_data_size_max_is_corruption() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"A=1");
    let size = DATA_HEADER + DATA_SIZE_MAX as u64 + 8;
    c.set(d + O_SIZE, size);
    let tmp = c.file();
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(tmp.path())
        .expect("open");
    f.set_len(d + size).expect("sparse growth");
    f.write_all_at(&(d + size - 272).to_le_bytes(), H_ARENA_SIZE)
        .expect("arena size");
    let jf = JournalFile::open(tmp.path()).expect("opens");
    let err = jf.data_payload(d).expect_err("refused");
    assert!(!err.is_over_limit(), "{err}");
    assert!(err.to_string().ends_with("has a bad size"), "{err}");
}

/// A payload refused by its stored size before it is read spends
/// nothing.
#[test]
fn a_payload_refused_before_reading_spends_nothing() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"MESSAGE=hello");
    let (_t, f) = c.write();
    let mut left = 12;
    let err = f.data_payload_spending(d, &mut left).expect_err("over");
    assert!(err.is_over_limit(), "{err}");
    assert_eq!(left, 12);
}

/// A hash table must start past the header and its own object
/// header.
#[test]
fn a_hash_table_without_room_for_its_object_header_is_refused() {
    let (mut c, _l) = journal(3);
    c.set(H_HASH_TABLE_OFFSET, 272);
    let (_t, f) = c.write();
    let err = f.find_data(b"U=x").expect_err("refused");
    assert!(err.to_string().contains("bad data hash table"), "{err}");
}

/// Every value of a table with several buckets is found at its own
/// object.
#[test]
fn every_value_is_found_in_its_bucket() {
    let (mut c, l) = journal(9);
    let (_t, f) = c.write();
    for (i, &m) in l.messages.iter().enumerate() {
        let found = f.find_data(format!("MESSAGE=m{i}").as_bytes());
        assert_eq!(found.expect("lookup").map(|d| d.offset), Some(m), "m{i}");
    }
    assert!(f.find_data(b"MESSAGE=m9").expect("lookup").is_none());
}

/// A candidate with the looked-for hash that can't be read fails the
/// lookup: it isn't passed over as another value.
#[test]
fn a_lookup_fails_on_a_corrupt_candidate_with_the_same_hash() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let want = b"U=x";
    c.data_raw(COMPRESSED_XZ, b"U=y", hash::jenkins64(want));
    c.data(want);
    let (_t, f) = c.write();
    let err = f.find_data(want).expect_err("corrupt candidate");
    assert!(err.to_string().contains(": xz: "), "{err}");
}

/// An I/O error's context is prefixed too; its source stays its own.
#[test]
fn a_context_prefixes_an_io_error() {
    let io = ReadErrorKind::Io {
        context: "read at 0x20".into(),
        source: std::io::Error::other("gone"),
    };
    let kind = in_context("entry 3's fields", io);
    assert_eq!(kind.to_string(), "entry 3's fields: read at 0x20");
    let source = std::error::Error::source(&kind).expect("a source");
    assert_eq!(source.to_string(), "gone");
}

#[test]
fn a_context_prefixes_an_over_limit_without_one() {
    assert_eq!(
        in_context("data 0x10", over("", 5)).to_string(),
        "data 0x10: payload over its limit of 5 bytes"
    );
    assert_eq!(
        in_context("data 0x10", over("xz", 5)).to_string(),
        "data 0x10: xz: payload over its limit of 5 bytes"
    );
}

/// xz output of exactly the limit is read; one byte over is over.
#[test]
fn xz_output_at_the_limit_reads() {
    assert_eq!(
        decompress_within(COMPRESSED_XZ, xz_sample(), 13, &mut 0).expect("fits"),
        b"MESSAGE=hello"
    );
    let err = decompress_within(COMPRESSED_XZ, xz_sample(), 12, &mut 0).expect_err("over");
    assert!(is_over(&err), "{err}");
}

/// An LZ4 payload of just its size field isn't "short".
#[test]
fn an_lz4_payload_of_just_its_size_is_not_short() {
    let r = decompress(COMPRESSED_LZ4, 0u64.to_le_bytes().to_vec());
    assert!(
        r.as_ref()
            .map_or_else(|e| !e.to_string().contains("short"), Vec::is_empty),
        "{r:?}"
    );
}

/// LZ4's claim bounds, at their edges: 255 times the block, and
/// `DATA_SIZE_MAX`; a claim at the caller's limit decodes.
#[test]
fn lz4_claims_at_their_bounds() {
    let lz4 = |claim: u64, block: &[u8]| {
        let mut raw = claim.to_le_bytes().to_vec();
        raw.extend_from_slice(block);
        raw
    };
    let five = [0x10, b'x', 0, 0, 0];
    // At 255 times the five block bytes: past the claim check, and
    // the block itself fails.
    let err = decompress(COMPRESSED_LZ4, lz4(5 * 255, &five)).expect_err("bad block");
    assert!(!err.to_string().contains("claims"), "{err}");
    let err = decompress(COMPRESSED_LZ4, lz4(5 * 255 + 1, &five)).expect_err("claim");
    assert!(err.to_string().contains("claims"), "{err}");
    // At DATA_SIZE_MAX, with a block that could hold it: over a
    // small limit, not corrupt; one more is corrupt.
    let big = vec![0u8; DATA_SIZE_MAX / 255 + 1];
    let max = DATA_SIZE_MAX as u64;
    let err = decompress_within(COMPRESSED_LZ4, lz4(max, &big), 100, &mut 0).expect_err("over");
    assert!(is_over(&err), "{err}");
    let err =
        decompress_within(COMPRESSED_LZ4, lz4(max + 1, &big), 100, &mut 0).expect_err("claim");
    assert!(err.to_string().contains("claims"), "{err}");
    // A claim of exactly the limit decodes, and spends its size.
    let text = [b'x'; 100];
    let mut raw = 100u64.to_le_bytes().to_vec();
    raw.extend_from_slice(&lz4_flex::block::compress(&text));
    let mut cost = 0;
    let out = decompress_within(COMPRESSED_LZ4, raw, 100, &mut cost).expect("fits");
    assert_eq!((out.as_slice(), cost), (&text[..], 100));
}

/// zstd's claim bound at its edge: 128 KiB per 4 stored bytes, plus
/// one block. A 12-byte frame may declare 512 KiB, not one byte more.
#[test]
fn a_zstd_claim_at_its_bound() {
    let frame = |content: u32| {
        let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x38];
        raw.extend_from_slice(&content.to_le_bytes());
        raw.extend_from_slice(&[0, 0]);
        raw
    };
    let err = decompress_within(COMPRESSED_ZSTD, frame(512 << 10), 100, &mut 0).expect_err("over");
    assert!(is_over(&err), "{err}");
    let err =
        decompress_within(COMPRESSED_ZSTD, frame((512 << 10) + 1), 100, &mut 0).expect_err("claim");
    assert!(err.to_string().contains("declares"), "{err}");
}

/// zstd content of exactly the limit decodes; one byte less is over.
#[test]
fn zstd_content_at_the_limit_decodes() {
    assert_eq!(
        decompress_within(COMPRESSED_ZSTD, zstd_sample(), 920, &mut 0)
            .expect("fits")
            .len(),
        920
    );
    let err = decompress_within(COMPRESSED_ZSTD, zstd_sample(), 919, &mut 0).expect_err("over");
    assert!(is_over(&err), "{err}");
}

/// A zstd stream failing part way spends its window (here 1 KiB), so
/// many small failures still add up.
#[test]
fn a_failing_zstd_stream_spends_its_window() {
    // Window 1 KiB, content 3, then a block of the reserved type 3.
    let mut raw = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x00, 3, 0, 0, 0];
    raw.extend_from_slice(&((3u32 << 3) | (3 << 1) | 1).to_le_bytes()[..3]);
    raw.extend_from_slice(b"A=1");
    let mut cost = 0;
    let err = decompress_within(COMPRESSED_ZSTD, raw, 4096, &mut cost).expect_err("bad block");
    assert!(err.to_string().starts_with("zstd: "), "{err}");
    assert_eq!(cost, 1024);
}

// Entry arrays and chains (ported in Task 2).

/// The chain at 272 with `n` links, newest first.
fn walk(f: &JournalFile, n: u64) -> Result<Vec<u64>> {
    EntriesRev::new(f, 272, n, None).collect()
}

/// Write the header's entry list (count and first array) to the file
/// and read it back, as a follow sees journald's updates.
fn set_list(t: &tempfile::NamedTempFile, f: &mut JournalFile, n: u64, array: u64) {
    let mut b = std::fs::read(t.path()).expect("read");
    b[152..160].copy_from_slice(&n.to_le_bytes());
    b[176..184].copy_from_slice(&array.to_le_bytes());
    std::fs::write(t.path(), &b).expect("write");
    f.refresh().expect("refresh");
}

fn split(walk: EntriesRev<'_>) -> Split {
    let mut s = Split {
        offsets: Vec::new(),
        error: None,
    };
    for r in walk {
        match r {
            Ok(off) => s.offsets.push(off),
            Err(e) => {
                s.error.get_or_insert(e);
            }
        }
    }
    s.offsets.reverse();
    s
}

/// A walk's readable offsets, in file order, and its first error.
struct Split {
    offsets: Vec<u64>,
    error: Option<ReadError>,
}

impl Split {
    /// The offsets of a walk that met no error.
    fn ok(self) -> Vec<u64> {
        if let Some(e) = self.error {
            panic!("walk failed: {e}");
        }
        self.offsets
    }
}

#[test]
fn a_repeated_offset_is_skipped() {
    let (_t, f) = file_with_array(&[1000, 1000, 2000]);
    assert_eq!(walk(&f, 3).expect("reads"), vec![2000, 1000]);
}

#[test]
fn a_decreasing_offset_is_corruption() {
    let (_t, f) = file_with_array(&[2000, 1000]);
    assert!(walk(&f, 2).is_err());
}

/// `n` counts links, repeats included (systemd 249 raises `n_entries`
/// once per item): an item past the n-th link was written after the
/// header was read and isn't returned.
#[test]
fn n_counts_raw_links_including_repeats() {
    let (_t, f) = file_with_array(&[1000, 1000, 2000, 3000]);
    assert_eq!(walk(&f, 3).expect("reads"), vec![2000, 1000]);
}

#[test]
fn the_inline_entry_repeated_by_the_chain_appears_once() {
    let (_t, f) = file_with_array(&[1000, 2000]);
    let d = DataRef {
        offset: 0,
        n_entries: 3,
        entry_offset: 1000,
        entry_array_offset: 272,
    };
    let got: Vec<u64> = f.entries_of_rev(&d).collect::<Result<_>>().expect("reads");
    assert_eq!(got, vec![2000, 1000]);
}

/// New in the crate: a DATA object's count covers the in-line entry
/// plus its array's links, so array items written after the count
/// was read aren't returned.
#[test]
fn a_data_objects_count_bounds_its_array() {
    let (_t, f) = file_with_array(&[2000, 3000, 4000]);
    let d = DataRef {
        offset: 0,
        n_entries: 3,
        entry_offset: 1000,
        entry_array_offset: 272,
    };
    let got: Vec<u64> = f.entries_of_rev(&d).collect::<Result<_>>().expect("reads");
    assert_eq!(got, vec![3000, 2000, 1000]);
}

/// A slot never written (an unclean shutdown) is skipped, as
/// sd-journal skips a bad item, and the walk goes on past it.
#[test]
fn a_zero_item_is_skipped() {
    let (_t, f) = file_with_array(&[1000, 0, 3000]);
    assert_eq!(walk(&f, 3).expect("reads"), vec![3000, 1000]);
}

/// Several arrays, one larger than a read chunk, with `n` ending inside
/// the last array: every item once, newest first, and none past `n`.
#[test]
fn a_chain_reads_back_across_arrays_and_chunks() {
    let first: Vec<u64> = (1..=4).map(|i| 4096 + i * 8).collect();
    let second: Vec<u64> = (5..=1204).map(|i| 4096 + i * 8).collect();
    let third: Vec<u64> = (1205..=1300).map(|i| 4096 + i * 8).collect();
    let (_t, f) = file_with_chain(&[&first, &second, &third]);
    let n = 1250;
    let want: Vec<u64> = (1..=n).rev().map(|i| 4096 + i * 8).collect();
    assert_eq!(walk(&f, n).expect("reads"), want);
    // Only what is asked for is read: the first few come from the end,
    // from one chunk of the last array, and the others aren't touched.
    let mut w = EntriesRev::new(&f, 272, n, None);
    let head: Vec<u64> = w.by_ref().take(3).collect::<Result<_>>().expect("reads");
    assert_eq!(
        head,
        vec![4096 + n * 8, 4096 + (n - 1) * 8, 4096 + (n - 2) * 8]
    );
    let left: Vec<u64> = w.arrays.iter().map(|a| a.1).collect();
    assert_eq!(left, vec![4, 1200, 0]);
    assert_eq!(w.buf.len(), 46 - 3);
}

/// The in-line entry is the oldest: one newer than the chain is
/// corruption, not a match out of order.
#[test]
fn an_inline_entry_newer_than_the_chain_is_corruption() {
    let (_t, f) = file_with_array(&[1000, 2000]);
    let d = DataRef {
        offset: 0,
        n_entries: 3,
        entry_offset: 3000,
        entry_array_offset: 272,
    };
    let got: Result<Vec<u64>> = f.entries_of_rev(&d).collect();
    assert_corrupt(
        &got.expect_err("refused"),
        "is newer than its entry array chain",
    );
    // The same chain with an older in-line entry reads.
    let older = DataRef {
        entry_offset: 500,
        ..d
    };
    let got: Vec<u64> = f
        .entries_of_rev(&older)
        .collect::<Result<_>>()
        .expect("reads");
    assert_eq!(got, vec![2000, 1000, 500]);
}

/// An entry array too short for its next link is refused, not read
/// past.
#[test]
fn a_short_entry_array_is_refused() {
    let (_t, f) = file_with_object(&object_bytes(OBJECT_ENTRY_ARRAY, 20, 24));
    let err = f.array_head(272).expect_err("refused");
    assert!(err.to_string().contains("short entry array"));
}

/// `EntriesRev::index` is each offset's place in the main list as
/// `entries_since` counts it, across arrays, with the zero slot and the
/// repeat it passes over counted: a follow goes on from there.
#[test]
fn entries_rev_indexes_each_offset_as_entries_since_counts_it() {
    let (t, mut f) = file_with_chain(&[&[1000, 0], &[1104, 1104, 1200, 1304]]);
    set_list(&t, &mut f, 5, 272);
    let mut walk = f.all_entries_rev();
    let mut got = Vec::new();
    while let Some(r) = walk.next() {
        got.push((r.expect("reads"), walk.index()));
    }
    assert_eq!(got, [(1200, 4), (1104, 3), (1000, 0)]);
    assert_eq!(f.entries_since(&mut None, 4).expect("reads"), [1200]);
    // An array past one chunk (`CHUNK_ITEMS`), behind a short one: the
    // items below the buffer count too.
    let long: Vec<u64> = (0..600).map(|k| 2000 + 104 * k).collect();
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &long]);
    set_list(&t, &mut f, 602, 272);
    let mut walk = f.all_entries_rev();
    let mut indexes = Vec::new();
    while let Some(r) = walk.next() {
        r.expect("reads");
        indexes.push(walk.index());
    }
    assert_eq!(indexes, (0..602).rev().collect::<Vec<u64>>());
}

#[test]
fn entries_since_reads_across_arrays_up_to_n_entries() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &[1200, 1304, 0, 0]]);
    set_list(&t, &mut f, 3, 272);
    let mut c = None;
    assert_eq!(
        f.entries_since(&mut c, 0).expect("reads"),
        vec![1000, 1104, 1200]
    );
    let mut c = None;
    assert_eq!(f.entries_since(&mut c, 1).expect("reads"), vec![1104, 1200]);
}

/// The cursor resumes where the last read stopped, also when that was
/// exactly the end of an array.
#[test]
fn entries_since_resumes_from_its_cursor() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &[1200, 1304, 1400, 1504]]);
    set_list(&t, &mut f, 2, 272);
    let mut c = None;
    assert_eq!(f.entries_since(&mut c, 0).expect("reads"), vec![1000, 1104]);
    set_list(&t, &mut f, 4, 272);
    assert_eq!(f.entries_since(&mut c, 2).expect("reads"), vec![1200, 1304]);
    assert_eq!(f.entries_since(&mut c, 4).expect("reads"), [] as [u64; 0]);
    set_list(&t, &mut f, 6, 272);
    assert_eq!(f.entries_since(&mut c, 4).expect("reads"), vec![1400, 1504]);
    // The cursor is on the second array, not back at the head.
    assert_eq!(c.map(|c| c.base), Some(2));
}

/// An item that can't be an entry offset comes back as it is, last,
/// so a bogus high one doesn't make the good items after it look out
/// of order.
#[test]
fn entries_since_returns_a_bogus_item_and_stops() {
    let (t, mut f) = file_with_chain(&[&[1000, 0xFFFF_FFF8, 1200, 1304]]);
    set_list(&t, &mut f, 4, 272);
    assert_eq!(
        f.entries_since(&mut None, 0).expect("reads"),
        vec![1000, 0xFFFF_FFF8]
    );
    assert_eq!(
        f.entries_since(&mut None, 2).expect("reads"),
        vec![1200, 1304]
    );
}

/// A slot not written below `n_entries` comes back as 0, last.
#[test]
fn entries_since_returns_a_zero_item_and_stops() {
    let (t, mut f) = file_with_chain(&[&[1000, 0, 1200]]);
    set_list(&t, &mut f, 3, 272);
    assert_eq!(f.entries_since(&mut None, 0).expect("reads"), vec![1000, 0]);
    assert_eq!(f.entries_since(&mut None, 2).expect("reads"), vec![1200]);
}

/// A file read while it had no entries (no entry array yet) is read
/// from its head once it has them: the empty read leaves no cursor.
#[test]
fn entries_since_after_an_empty_read() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104]]);
    set_list(&t, &mut f, 0, 0);
    let mut c = None;
    assert_eq!(f.entries_since(&mut c, 0).expect("reads"), [] as [u64; 0]);
    set_list(&t, &mut f, 2, 272);
    assert_eq!(f.entries_since(&mut c, 0).expect("reads"), vec![1000, 1104]);
}

/// A read gives at most one chunk (`CHUNK_ITEMS`) of offsets, across
/// arrays, and the next read goes on from there: a follow behind a
/// long backlog holds one chunk at a time.
#[test]
fn entries_since_reads_at_most_one_chunk() {
    let long: Vec<u64> = (0..600).map(|k| 2000 + 104 * k).collect();
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &long]);
    set_list(&t, &mut f, 602, 272);
    let mut c = None;
    let first = f.entries_since(&mut c, 0).expect("reads");
    assert_eq!(first.len(), 512);
    assert_eq!(first[..2], [1000, 1104]);
    assert_eq!(first[2..], long[..510]);
    assert_eq!(f.entries_since(&mut c, 512).expect("reads"), long[510..]);
    assert_eq!(f.entries_since(&mut c, 602).expect("idle"), [] as [u64; 0]);
}

#[test]
fn entries_since_refuses_a_decreasing_offset() {
    let (t, mut f) = file_with_chain(&[&[2000], &[1000]]);
    set_list(&t, &mut f, 2, 272);
    assert!(f.entries_since(&mut None, 0).is_err());
}

// New in the crate: `entries_since`'s edges (found by cargo-mutants).

/// The file's own list names each entry once, so a repeat there is
/// out of order too (only DATA objects' lists repeat, on 249).
#[test]
fn entries_since_refuses_a_repeated_offset() {
    let (t, mut f) = file_with_chain(&[&[1000, 1000]]);
    set_list(&t, &mut f, 2, 272);
    let err = f.entries_since(&mut None, 0).expect_err("repeat");
    assert!(err.to_string().contains("is out of order"), "{err}");
}

/// A read that stops at `n_entries` inside an array keeps its cursor
/// on that array, to resume there.
#[test]
fn entries_since_stopping_inside_an_array_stays_on_it() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &[1200, 1304]]);
    set_list(&t, &mut f, 1, 272);
    let mut c = None;
    assert_eq!(f.entries_since(&mut c, 0).expect("reads"), vec![1000]);
    assert_eq!(c.map(|c| (c.at, c.base)), Some((272, 0)));
}

/// A header counting entries with no entry array is corrupt, and is
/// read as empty without a report. This pins the prototype's
/// behaviour (the whole-file walk does the same); the follow task
/// decides whether to report it, as `entries_of_rev` reports the same
/// shape in a DATA object.
#[test]
fn entries_since_with_a_count_and_no_array_reads_nothing_unreported() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104]]);
    set_list(&t, &mut f, 2, 0);
    assert_eq!(
        f.entries_since(&mut None, 0).expect("reads"),
        [] as [u64; 0]
    );
}

/// A read from before the cursor's array (a rewind) starts again from
/// the chain's head rather than reading back from the cursor.
#[test]
fn entries_since_from_before_its_cursor_starts_from_the_head() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &[1200, 1304, 1400, 1504]]);
    set_list(&t, &mut f, 4, 272);
    let mut c = None;
    assert_eq!(
        f.entries_since(&mut c, 0).expect("reads"),
        vec![1000, 1104, 1200, 1304]
    );
    assert_eq!(c.map(|c| c.base), Some(2));
    assert_eq!(
        f.entries_since(&mut c, 1).expect("reads"),
        vec![1104, 1200, 1304]
    );
}

/// An idle wake (nothing past `n_entries`) reads no entry array: one
/// past `n`, here a broken one, isn't touched.
#[test]
fn entries_since_at_n_reads_no_array() {
    let (t, mut f) = file_with_chain(&[&[1000, 1104], &[1200, 1304]]);
    set_list(&t, &mut f, 2, 272);
    let mut c = None;
    assert_eq!(f.entries_since(&mut c, 0).expect("reads"), vec![1000, 1104]);
    assert_eq!(c.map(|c| (c.at, c.base)), Some((312, 2)));
    let mut b = std::fs::read(t.path()).expect("read");
    b[312] = 0; // the second array's type byte
    std::fs::write(t.path(), &b).expect("write");
    assert_eq!(f.entries_since(&mut c, 2).expect("idle"), [] as [u64; 0]);
}

/// No more entries are read than the arena could hold, whatever the
/// header counts: 64 bytes each past the header. The items name
/// offsets inside the array itself, which is fine here because
/// `entries_since` never reads the entries.
#[test]
fn entries_since_reads_no_more_than_the_arena_holds() {
    let mut c = Crafted::new();
    let items: Vec<u64> = (0..70).map(|k| 272 + 8 * k).collect();
    let array = c.array(&items, items.len(), 0);
    c.set(H_N_ENTRIES, 70);
    c.set(H_ENTRY_ARRAY_OFFSET, array);
    let (_t, f) = c.write();
    let room = (c.b.len() as u64 - 272) / ENTRY_HEADER;
    assert_eq!(room, 9);
    let got = f.entries_since(&mut None, 0).expect("reads");
    assert_eq!(got, items[..9]);
}

#[test]
fn all_entries_is_in_file_order() {
    let (_t, mut f) = file_with_array(&[1000, 2000, 3000]);
    f.header.entry_array_offset = 272;
    f.header.n_entries = 3;
    assert_eq!(f.all_entries().expect("reads"), vec![1000, 2000, 3000]);
}

/// An array whose items go out of order is left at that point, and
/// the older arrays are still walked, as sd-journal moves back to the
/// previous array going up; the error comes at the gap.
#[test]
fn an_out_of_order_array_is_left_and_the_older_ones_walked() {
    let (_t, f) = file_with_chain(&[&[1000, 2000], &[3000, 9000, 4000, 5000]]);
    let got: Vec<std::result::Result<u64, ()>> = EntriesRev::new(&f, 272, 6, None)
        .map(|r| r.map_err(|_| ()))
        .collect();
    // The error at the gap, where the array was left.
    assert_eq!(got, vec![Ok(5000), Ok(4000), Err(()), Ok(2000), Ok(1000)]);
}

/// An item that can't be an entry offset (a bogus low value) is
/// refused before it becomes the order check's reference: it doesn't
/// make every older item look out of order.
#[test]
fn a_bogus_low_item_hides_nothing_else() {
    let (_t, f) = file_with_chain(&[&[1000, 2000], &[3000, 0x10, 5000]]);
    let s = split(EntriesRev::new(&f, 272, 5, None));
    assert!(s.error.is_some());
    assert_eq!(s.offsets, vec![1000, 2000, 3000, 5000]);
}

/// New in the crate: an array whose items can't be read any more (the
/// file cut short after the walk learnt the chain's shape) is left
/// with an error, and the older arrays are still walked.
#[test]
fn an_array_cut_off_after_the_walk_starts_is_left() {
    let (t, f) = file_with_chain(&[&[1000, 2000], &[3000, 4000]]);
    let mut walk = EntriesRev::new(&f, 272, 4, None);
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(272 + 40 + 24)
        .expect("truncate");
    let got: Vec<std::result::Result<u64, ReadErrorKind>> =
        walk.by_ref().map(|r| r.map_err(|e| e.kind)).collect();
    assert!(
        matches!(got.first(), Some(Err(ReadErrorKind::Io { .. }))),
        "{got:?}"
    );
    assert_eq!(
        got[1..]
            .iter()
            .map(|r| r.as_ref().ok().copied())
            .collect::<Vec<_>>(),
        vec![Some(2000), Some(1000)]
    );
}

/// A chain cut short hides its newest entries: the error comes first,
/// so a caller taking only the newest few still sees it.
#[test]
fn a_chain_cut_short_reports_before_its_older_entries() {
    let (t, f) = file_with_chain(&[&[1000, 2000], &[3000, 4000]]);
    let mut b = std::fs::read(t.path()).expect("read");
    // The second array's type byte.
    b[272 + 24 + 16] = 0;
    std::fs::write(t.path(), &b).expect("write");
    let mut walk = EntriesRev::new(&f, 272, 4, None);
    assert!(walk.next().expect("an item").is_err());
    assert_eq!(walk.next().expect("an item").expect("readable"), 2000);
}

/// The crafted journal itself is valid, so each corruption test below
/// changes one thing.
#[test]
fn the_crafted_journal_reads_back() {
    let (mut c, l) = journal(5);
    let (_t, f) = c.write();
    assert_eq!(split(f.all_entries_rev()).ok(), l.entries);
    let shared = f.find_data(b"U=x").expect("lookup").expect("found");
    assert_eq!(split(f.entries_of_rev(&shared)).ok(), l.entries);
    let entry = f.entry(l.entries[3]).expect("entry");
    assert_eq!(entry.items, vec![l.shared, l.messages[3]]);
    let payload = f.data_payload(l.messages[3]).expect("payload");
    assert_eq!(payload, b"MESSAGE=m3");
    let all = f.all_data().expect("hash table");
    assert_eq!(all.len(), 6);
    for (off, stored) in all {
        assert_eq!(f.hash(&f.data_payload(off).expect("payload")), stored);
    }
}

/// The entries' seqnums a walk gives from here on.
fn rest_seqnums(f: &JournalFile, it: &mut EntriesRev<'_>) -> Vec<u64> {
    it.map(|off| f.entry(off.expect("an offset")).expect("an entry").seqnum)
        .collect()
}

/// `seek_below` drops the items newer than the cursor, in the array
/// being read or the older ones, and the walk goes on from the newest
/// item left, its index kept; one that can't tell changes nothing.
#[test]
fn a_seek_drops_the_newer_items_of_a_chain() {
    each_format(|format| {
        let (mut c, l) = journal_in(format, 40);
        let a1 = c.array(&l.entries[..4], 4, 0);
        let a2 = c.array(&l.entries[4..12], 8, 0);
        let a3 = c.array(&l.entries[12..], 32, 0);
        c.set(a1 + A_NEXT, a2);
        c.set(a2 + A_NEXT, a3);
        c.set(H_ENTRY_ARRAY_OFFSET, a1);
        let (_t, f) = c.write();
        let newer = |below: u64| {
            let f = &f;
            move |off: u64| f.entry(off).ok().map(|e| e.seqnum > below)
        };
        // In the array being read: from seqnum 35 on.
        let mut it = f.all_entries_rev();
        let first: Vec<u64> = it.by_ref().take(3).map(|o| o.expect("offset")).collect();
        assert_eq!(first, [l.entries[39], l.entries[38], l.entries[37]]);
        assert!(it.seek_below(&mut newer(35)));
        assert_eq!(it.next().map(|o| o.expect("offset")), Some(l.entries[34]));
        assert_eq!(it.index(), 34);
        assert_eq!(
            rest_seqnums(&f, &mut it),
            (1..=34).rev().collect::<Vec<_>>()
        );
        // In an older array: from seqnum 10 on.
        let mut it = f.all_entries_rev();
        it.next();
        assert!(it.seek_below(&mut newer(10)));
        assert_eq!(it.next().map(|o| o.expect("offset")), Some(l.entries[9]));
        assert_eq!(it.index(), 9);
        assert_eq!(rest_seqnums(&f, &mut it), (1..=9).rev().collect::<Vec<_>>());
        // In the first array, and every item newer: nothing left.
        let mut it = f.all_entries_rev();
        it.next();
        assert!(it.seek_below(&mut newer(2)));
        assert_eq!(rest_seqnums(&f, &mut it), [2, 1]);
        let mut it = f.all_entries_rev();
        it.next();
        assert!(it.seek_below(&mut newer(0)));
        assert_eq!(rest_seqnums(&f, &mut it), [] as [u64; 0]);
        // Nothing newer: nothing dropped.
        let mut it = f.all_entries_rev();
        it.next();
        assert!(it.seek_below(&mut newer(40)));
        assert_eq!(rest_seqnums(&f, &mut it).len(), 39);
        // An entry that can't be told: nothing changes.
        let mut it = f.all_entries_rev();
        it.next();
        assert!(!it.seek_below(&mut |_| None));
        assert_eq!(
            rest_seqnums(&f, &mut it),
            (1..=39).rev().collect::<Vec<_>>()
        );
    });
}

/// An item that is 0, or no entry's offset, met by the bisect leaves
/// the walk as it was: it goes on an item at a time.
#[test]
fn a_seek_over_a_bad_item_changes_nothing() {
    each_format(|format| {
        for bad in [0, 12] {
            let (mut c, l) = journal_in(format, 40);
            // The bisect's first probe of the 39 items left: item 19.
            c.set_array_item(l.main_array, 19, bad);
            let (_t, f) = c.write();
            let mut it = f.all_entries_rev();
            it.next();
            let mut probed = 0;
            assert!(!it.seek_below(&mut |off| {
                probed += 1;
                f.entry(off).ok().map(|e| e.seqnum > 5)
            }));
            assert_eq!(probed, 0, "bad {bad}");
            assert_eq!(it.next().map(|o| o.expect("offset")), Some(l.entries[38]));
        }
    });
}

#[test]
fn an_entry_array_running_past_the_arena_ends_the_walk() {
    let (mut c, l) = journal(3);
    c.set(l.main_array + O_SIZE, 1 << 40);
    let (_t, f) = c.write();
    let walk = split(f.all_entries_rev());
    assert!(walk.error.is_some());
    assert_eq!(walk.offsets, [] as [u64; 0]);
}

#[test]
fn an_array_linking_to_itself_or_backwards_ends_the_walk() {
    for back in [0, 8, 64] {
        let (mut c, l) = journal(3);
        c.set(l.main_array + A_NEXT, l.main_array - back);
        c.set(H_N_ENTRIES, 10);
        let (_t, f) = c.write();
        let walk = split(f.all_entries_rev());
        assert!(walk.error.is_some(), "back {back}");
        assert_eq!(walk.offsets, l.entries);
    }
}

/// Objects never overlap: journald appends each after the last. A link
/// into the current object's own bytes, which a crafted file can make
/// look like an array, is corruption; refusing it also keeps a walk
/// linear in the file's size.
#[test]
fn an_array_linking_into_its_own_body_ends_the_walk() {
    let (mut c, l) = journal(3);
    c.set(l.main_array + A_NEXT, l.main_array + A_ITEMS);
    c.set(H_N_ENTRIES, 10);
    let (_t, f) = c.write();
    let walk = split(f.all_entries_rev());
    let err = walk.error.expect("refused");
    assert!(err.to_string().contains("doesn't point past"), "{err}");
    assert_eq!(walk.offsets, l.entries);
}

#[test]
fn links_outside_the_arena_are_refused() {
    let (mut c, l) = journal(3);
    let end = c.b.len() as u64;
    c.set(l.main_array + A_NEXT, end + 4096);
    c.set(H_N_ENTRIES, 10);
    c.set(l.messages[2] + D_ENTRY_ARRAY, end + 8);
    c.set(l.messages[2] + D_N_ENTRIES, 3);
    c.set(l.entries[1] + E_ITEMS, end + 16);
    let (_t, f) = c.write();
    let walk = split(f.all_entries_rev());
    assert!(walk.error.is_some());
    assert_eq!(walk.offsets, l.entries);
    let entry = f.entry(l.entries[1]).expect("the entry itself is fine");
    assert!(f.data_payload(entry.items[0]).is_err());
    let message = f.find_data(b"MESSAGE=m2").expect("lookup").expect("found");
    let walk = split(f.entries_of_rev(&message));
    assert!(walk.error.is_some());
    assert_eq!(walk.offsets, vec![l.entries[2]]);
}

/// A file cut short (a copy cut off, or a full disk): what lies before
/// the cut is still read, the rest is an error.
#[test]
fn a_truncated_file_still_reads_what_lies_before_the_cut() {
    let (mut c, l) = journal(6);
    let (t, _f) = c.write();
    let cut = l.entries[4] + 8;
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(cut)
        .expect("truncate");
    let f = JournalFile::open(t.path()).expect("opens");
    let walk = split(f.all_entries_rev());
    assert!(walk.error.is_some());
    assert_eq!(walk.offsets, l.entries[..4]);
    for &offset in &l.entries[..4] {
        let entry = f.entry(offset).expect("before the cut");
        assert!(f.data_payload(entry.items[1]).is_ok());
    }
    assert!(f.entry(l.entries[4]).is_err());
    assert!(f.entry(l.entries[5]).is_err());
}

/// sd-journal refuses the whole file over these (journal-file.c,
/// `hash_table_is_valid`). This reader still reads its entries, but no
/// lookup goes through the table, so a bad size can't silently find
/// nothing.
#[test]
fn a_bad_hash_table_size_fails_lookups_not_the_file() {
    for size in [0, 8, 7 * 16 + 8, 1 << 40] {
        let (mut c, l) = journal(3);
        c.set(H_HASH_TABLE_SIZE, size);
        let (_t, f) = c.write();
        assert!(f.find_data(b"U=x").is_err(), "size {size}");
        assert!(f.all_data().is_err(), "size {size}");
        let walk = split(f.all_entries_rev()).ok();
        assert_eq!(walk, l.entries);
    }
}

#[test]
fn a_data_object_with_one_of_entry_offset_and_count_is_corruption() {
    let (_t, f) = file_with_array(&[]);
    let d = |n_entries, entry_offset| DataRef {
        offset: 0,
        n_entries,
        entry_offset,
        entry_array_offset: 0,
    };
    // A count with no in-line entry: corruption.
    assert!(split(f.entries_of_rev(&d(2, 0))).error.is_some());
    // An in-line entry not counted yet: journald mid-link, nothing to
    // read and nothing wrong.
    let s = split(f.entries_of_rev(&d(0, 1000)));
    assert!(s.error.is_none() && s.offsets.is_empty());
}

/// `DecompressScratch` reuses its zstd `FrameDecoder` and chunk buffer across
/// valid frames, drops the decoder on a corrupt frame so no state leaks, and
/// recovers cleanly on the next valid frame.
#[test]
fn zstd_scratch_reuses_decoder_and_recovers_after_corrupt_frame() {
    let good = zstd_sample();
    let expected = decompress(COMPRESSED_ZSTD, good.clone()).expect("reference");
    let mut scratch = DecompressScratch::default();
    let mut cost = 0;
    let first = decompress_compressed(
        COMPRESSED_ZSTD,
        &good,
        DATA_SIZE_MAX,
        &mut cost,
        Some(&mut scratch),
    )
    .expect("first decode");
    assert_eq!(first, expected);
    assert!(scratch.zstd.is_some());
    assert!(scratch.chunk.len() >= expected.len().min(64 * 1024));

    let mut corrupt_frame = good.clone();
    let last = corrupt_frame.len() - 1;
    corrupt_frame[last] ^= 0xff;
    let err = decompress_compressed(
        COMPRESSED_ZSTD,
        &corrupt_frame,
        DATA_SIZE_MAX,
        &mut cost,
        Some(&mut scratch),
    );
    assert!(err.is_err());
    assert!(scratch.zstd.is_none(), "corrupt frame drops cached decoder");

    let second = decompress_compressed(
        COMPRESSED_ZSTD,
        &good,
        DATA_SIZE_MAX,
        &mut cost,
        Some(&mut scratch),
    )
    .expect("second decode after error");
    assert_eq!(second, expected);
    assert!(scratch.zstd.is_some());

    // A frame whose declared content size exceeds `ZSTD_REUSE_WINDOW_MAX / 2`
    // uses the one-shot decoder path without pinning a large `FrameDecoder` in
    // `scratch.zstd`, while still reusing `scratch.chunk`.
    // Single-segment frame: magic + FHD(0x60 = 2-byte FCS + single segment) +
    // FCS(0.. -> 256 + 150_000) -> use 4-byte FCS (0xa0) for 150 KiB raw block.
    let big_len: usize = 150 * 1024; // window = 300 KiB > ZSTD_REUSE_WINDOW_MAX (256 KiB)
    let mut big_frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0xa0];
    big_frame.extend_from_slice(&u32::try_from(big_len).unwrap().to_le_bytes());
    // Two raw blocks: 128 KiB (not last) + 22 KiB (last).
    let b1: u32 = (128 * 1024) << 3;
    big_frame.extend_from_slice(&b1.to_le_bytes()[..3]);
    big_frame.resize(big_frame.len() + 128 * 1024, b'a');
    let b2: u32 = ((22 * 1024) << 3) | 1;
    big_frame.extend_from_slice(&b2.to_le_bytes()[..3]);
    big_frame.resize(big_frame.len() + 22 * 1024, b'b');
    let mut big_scratch = DecompressScratch::default();
    let decoded_big = decompress_compressed(
        COMPRESSED_ZSTD,
        &big_frame,
        DATA_SIZE_MAX,
        &mut cost,
        Some(&mut big_scratch),
    )
    .expect("large-window one-shot decode");
    assert_eq!(decoded_big.len(), big_len);
    assert!(big_scratch.zstd.is_none());
    assert_eq!(big_scratch.chunk.len(), 64 * 1024);

    // Content-size mismatch (frame declares 10 bytes, raw block has 5) drops
    // the cached `FrameDecoder`.
    let mut mismatch = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, 10];
    let blk: u32 = (5 << 3) | 1; // last raw block of 5 bytes
    mismatch.extend_from_slice(&blk.to_le_bytes()[..3]);
    mismatch.extend_from_slice(b"hello");
    assert!(
        decompress_compressed(
            COMPRESSED_ZSTD,
            &mismatch,
            DATA_SIZE_MAX,
            &mut cost,
            Some(&mut scratch),
        )
        .is_err()
    );
    assert!(scratch.zstd.is_none(), "size mismatch drops cached decoder");
}

/// An entry larger than `READ_GUESS` (1024 bytes) takes the heap fallback in
/// `entry_before` and reads every item accurately.
#[test]
fn entry_before_reads_large_entry_past_read_guess() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let data = c.data(b"K=v");
    // 80 non-compact items: 64 + 80 * 16 = 1344 bytes > READ_GUESS (1024).
    let items = vec![data; 80];
    let entry_off = c.entry(1, &items);
    let (_t, f) = c.write();
    let entry = f.entry(entry_off).expect("large entry reads");
    assert_eq!(entry.seqnum, 1);
    assert_eq!(entry.items.len(), 80);
    assert!(entry.items.iter().all(|&o| o == data));
}

/// A payload's object of exactly `READ_GUESS` bytes comes whole from its
/// one pread, and of a byte more from a second for the rest; the bytes
/// and the cost (the whole object, header included) are the same, stored
/// as written and compressed, in either format.
#[test]
fn a_payload_at_and_past_the_first_read() {
    /// A zstd frame of `content` in one raw block (a single segment, its
    /// window the content), 12 bytes longer.
    fn raw_frame(content: &[u8]) -> Vec<u8> {
        let n = u32::try_from(content.len()).expect("small");
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0xa0];
        frame.extend_from_slice(&n.to_le_bytes());
        frame.extend_from_slice(&((n << 3) | 1).to_le_bytes()[..3]);
        frame.extend_from_slice(content);
        frame
    }
    each_format(|format| {
        for (size, preads) in [(1023, 1), (1024, 1), (1025, 2)] {
            let mut c = Crafted::new_in(format);
            c.hash_table(1);
            let stored = size - at(format.payload_at());
            let text: Vec<u8> = b"MESSAGE=".iter().copied().chain(b'!'..=b'~').collect();
            let payload = |n: usize| -> Vec<u8> { text.iter().copied().cycle().take(n).collect() };
            let plain = c.data(&payload(stored));
            let packed = c.data_raw(COMPRESSED_ZSTD, &raw_frame(&payload(stored - 12)), 0);
            // Objects after it, so the first read isn't cut by the arena.
            c.data(&payload(2048));
            let t = c.file();
            let opener = Opener::default();
            let f = JournalFile::open_with(t.path(), &opener).expect("opens");
            for (data, len, decoded) in [(plain, stored, 0), (packed, stored - 12, stored - 12)] {
                let before = opener.counts().preads;
                let mut left = 100_000;
                let read = f.data_payload_spending(data, &mut left).expect("reads");
                assert_eq!(read, payload(len), "{format:?}, {size} bytes");
                assert_eq!(opener.counts().preads - before, preads, "{size} bytes");
                assert_eq!(100_000 - left, size + decoded, "{format:?}, {size} bytes");
                // Refused at its head, before the cost: one pread.
                let before = opener.counts().preads;
                let mut left = stored - 1;
                let err = f.data_payload_spending(data, &mut left).expect_err("over");
                assert!(err.is_over_limit(), "{err}");
                assert_eq!(left, stored - 1);
                assert_eq!(opener.counts().preads - before, 1, "{size} bytes");
            }
        }
    });
}
