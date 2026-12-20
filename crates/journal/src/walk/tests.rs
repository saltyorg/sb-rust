use super::*;
use crate::testing::crafted::{self, *};
use crate::{KnownBad, Position};

/// A page's files and errors, with its bounds set apart: the
/// prototype's `Journal`, which its tests drive.
struct Opened {
    files: Vec<JournalFile>,
    errors: ReadErrors,
    payload_limit: usize,
    held_limit: usize,
}

impl Opened {
    fn new(paths: &[PathBuf]) -> Self {
        let mut errors = ReadErrors::default();
        let (files, failed) = open(paths, &Opener::default(), crate::OUTPUT_DEFAULT);
        for e in failed {
            errors.add_open(e);
        }
        Self {
            files,
            errors,
            payload_limit: crate::OUTPUT_DEFAULT,
            held_limit: crate::OUTPUT_DEFAULT,
        }
    }

    fn tail(&mut self, groups: &[Group], n: usize, before: Option<&Cursor>) -> Vec<Record> {
        let at = before.map_or(Position::Tail, |c| Position::Before(*c));
        self.page(groups, n, &at).records
    }

    fn page(&mut self, groups: &[Group], n: usize, at: &Position) -> Paged {
        let bounds = Bounds {
            payload: self.payload_limit,
            held: self.held_limit,
        };
        page(
            &self.files,
            groups,
            n,
            at,
            bounds,
            &BootOrder::none(),
            &mut self.errors,
        )
    }
}

/// `end`, from the files' `lasts`, with no boot step.
fn end_of(files: &[JournalFile], errors: &mut ReadErrors) -> PageEnd {
    let lasts = lasts(files, errors);
    let counts: Vec<u64> = files.iter().map(|f| f.header.n_entries).collect();
    end(files, &lasts, &counts, &BootOrder::none())
}

fn one(path: &Path) -> Opened {
    Opened::new(&[path.to_path_buf()])
}

fn texts(errors: &ReadErrors) -> Vec<String> {
    errors.shown.iter().map(ToString::to_string).collect()
}

fn cursor(seqnum_id: u8, seqnum: u64, boot: u8, mono: u64, real: u64) -> Cursor {
    Cursor {
        seqnum_id: [seqnum_id; 16],
        seqnum,
        boot_id: [boot; 16],
        monotonic: mono,
        realtime: real,
        xor_hash: 0,
    }
}

fn rec(seqnum_id: u8, seqnum: u64, boot: u8, mono: u64, real: u64) -> Candidate {
    Candidate {
        location: cursor(seqnum_id, seqnum, boot, mono, real),
        file: 0,
        offset: 0,
        items: None,
    }
}

/// `newest` over walks given newest first, as realtimes oldest first.
fn newest_of(walks: Vec<Vec<Candidate>>, n: usize) -> Vec<u64> {
    let mut errors = ReadErrors::default();
    let walks = walks.into_iter().map(|w| w.into_iter().map(Ok)).collect();
    let (out, _more) = newest(
        &mut Merge::new(walks, &BootOrder::none()),
        n,
        usize::MAX,
        usize::MAX,
        &mut errors,
    );
    assert!(errors.is_empty(), "{:?}", texts(&errors));
    out.iter().map(|c| c.location.realtime).collect()
}

/// Newest first across files, a flushed copy once (from the earlier
/// file), and no more than `n`.
#[test]
fn newest_takes_the_last_n_and_drops_flushed_copies() {
    let run = vec![rec(1, 2, 9, 20, 200), rec(1, 1, 9, 10, 100)];
    let var = vec![
        rec(2, 3, 9, 30, 300),
        rec(2, 2, 9, 20, 200),
        rec(2, 1, 9, 10, 100),
    ];
    let other = vec![rec(3, 7, 8, 5, 150)];
    let all = newest_of(vec![run.clone(), var.clone(), other.clone()], 10);
    assert_eq!(all, vec![100, 150, 200, 300]);
    assert_eq!(newest_of(vec![run, var, other], 2), vec![200, 300]);
}

/// The comparator isn't transitive: x < y (same seqnum id), y < z (same
/// boot), z < x (realtime). Going backwards, as journalctl's `-n` does
/// (`seek_tail`, `previous_skip`), x is taken, then y isn't strictly before
/// it and is dropped, then z is. journalctl then prints forward from z:
/// z, then x (its forward seek from z finds nothing in y's file by
/// monotonic time, and x by realtime).
#[test]
fn newest_walks_backwards_like_journalctl() {
    let x = rec(1, 1, 0xa, 5, 300);
    let y = rec(1, 2, 0xb, 1, 100);
    let z = rec(2, 1, 0xb, 9, 200);
    assert!(x.location.order(&y.location, &BootOrder::none()).is_lt());
    assert!(y.location.order(&z.location, &BootOrder::none()).is_lt());
    assert!(z.location.order(&x.location, &BootOrder::none()).is_lt());
    assert_eq!(
        newest_of(vec![vec![y], vec![z], vec![x]], 2),
        vec![200, 300]
    );
}

/// Equal heads (a flushed copy): the earlier file's is kept.
#[test]
fn newest_keeps_the_earlier_file_on_a_tie() {
    let mut copies: Vec<Candidate> = (0..3).map(|_| rec(1, 1, 9, 10, 100)).collect();
    for (i, c) in copies.iter_mut().enumerate() {
        c.file = i;
        c.location.seqnum_id = [u8::try_from(i).expect("small"); 16];
    }
    let walks = copies
        .into_iter()
        .map(|c| vec![Ok(c)].into_iter())
        .collect();
    let mut errors = ReadErrors::default();
    let (out, _more) = newest(
        &mut Merge::new(walks, &BootOrder::none()),
        10,
        usize::MAX,
        usize::MAX,
        &mut errors,
    );
    assert_eq!(out.iter().map(|c| c.file).collect::<Vec<_>>(), vec![0]);
}

/// A walk's error is reported and the walk goes on: what it gives
/// before and after stands.
#[test]
fn newest_reports_a_walk_error_and_goes_on() {
    let good = vec![Ok(rec(1, 2, 9, 20, 200)), Ok(rec(1, 1, 9, 10, 100))];
    let bad = vec![
        Ok(rec(2, 5, 8, 50, 250)),
        Err(ReadError::of_page(ReadErrorKind::Corrupt("broken".into()))),
        Ok(rec(2, 4, 8, 40, 150)),
    ];
    let mut errors = ReadErrors::default();
    let (out, _more) = newest(
        &mut Merge::new(vec![good.into_iter(), bad.into_iter()], &BootOrder::none()),
        10,
        usize::MAX,
        usize::MAX,
        &mut errors,
    );
    let got: Vec<u64> = out.iter().map(|c| c.location.realtime).collect();
    assert_eq!(got, vec![100, 150, 200, 250]);
    assert_eq!(texts(&errors), vec!["broken".to_string()]);
}

/// journald 249 writes an entry again as the first of the next file
/// when a rotation interrupts it: the same times and hash, the next
/// seqnum of the same seqnum id. journalctl's tail shows both; so does
/// `newest`, as sd-journal's order calls the second newer.
#[test]
fn newest_keeps_a_rotation_double_write() {
    let old = vec![rec(1, 2, 9, 20, 200), rec(1, 1, 9, 10, 100)];
    let new = vec![rec(1, 4, 9, 30, 300), rec(1, 3, 9, 20, 200)];
    let mut errors = ReadErrors::default();
    let walks = vec![old.into_iter().map(Ok), new.into_iter().map(Ok)];
    let (out, _more) = newest(
        &mut Merge::new(walks, &BootOrder::none()),
        10,
        usize::MAX,
        usize::MAX,
        &mut errors,
    );
    let got: Vec<u64> = out.iter().map(|c| c.location.seqnum).collect();
    assert_eq!(got, vec![1, 2, 3, 4]);
}

/// The output limit `k` entries of `journal` take, read newest or
/// oldest first: the shared `U=x` object once (16 + 48 + 3 bytes),
/// then per entry its MESSAGE object (16 + 48 + 10) and two fields.
fn per_record(k: usize) -> usize {
    per_record_in(Format::Regular, k)
}

/// `per_record` in `format`: a compact DATA object's header is 8 bytes
/// longer.
fn per_record_in(format: Format, k: usize) -> usize {
    let header = usize::try_from(format.payload_at()).expect("small");
    header + 3 + k * (header + 10 + 2 * std::mem::size_of::<Field>())
}

/// An entry listing one DATA object over and over reads it once (the
/// page's cache), and spends a field's size on every listing: it is
/// refused once the limit runs out.
#[test]
fn an_entry_over_the_output_limit_is_refused() {
    let (mut c, layout) = crafted::journal(1);
    let items = vec![layout.messages[0]; 50];
    let big = c.entry(9, &items);
    let (_t, f) = c.write();
    let e = f.entry(big).expect("entry");
    let field = std::mem::size_of::<Field>();
    let mut left = 74 + 49 * field;
    let err = record(&f, &e, &mut Payloads::default(), 0, &mut left).expect_err("over");
    assert!(err.is_over_limit(), "{err}");
    let mut left = 74 + 50 * field;
    let r = record(&f, &e, &mut Payloads::default(), 0, &mut left).expect("fits exactly");
    assert_eq!((r.fields.len(), left), (50, 0));
}

/// Empty payloads cost their object and their fields too, so an entry
/// listing one over and over can't read without end under the limit.
#[test]
fn empty_payloads_spend_the_output_limit() {
    let (mut c, _l) = crafted::journal(1);
    let empty = c.data(b"");
    let big = c.entry(9, &vec![empty; 1000]);
    let (_t, f) = c.write();
    let e = f.entry(big).expect("entry");
    let mut left = 64 + 999 * std::mem::size_of::<Field>();
    let err = record(&f, &e, &mut Payloads::default(), 0, &mut left).expect_err("over");
    assert!(err.is_over_limit(), "{err}");
}

fn messages(records: &[Record]) -> Vec<String> {
    records
        .iter()
        .flat_map(Record::fields)
        .filter(|(name, _)| *name == b"MESSAGE")
        .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
        .collect()
}

fn u_is_x() -> Vec<Group> {
    vec![vec![vec![b"U=x".to_vec()]]]
}

/// One list walked without the merge gives an offset met twice in a
/// row once, as `union` does, across the error between: here an
/// array out of order is left, and the older one starts with the
/// entry given last.
#[test]
fn one_list_gives_a_repeat_across_an_error_once() {
    each_format(|format| {
        let (mut c, l) = crafted::journal_in(format, 3);
        let (e0, e1, e2) = (l.entries[0], l.entries[1], l.entries[2]);
        let a1 = c.array(&[e0, e1], 2, 0);
        let a2 = c.array(&[e2, e1], 2, 0);
        c.set(a1 + A_NEXT, a2);
        c.set(H_ENTRY_ARRAY_OFFSET, a1);
        c.set(H_N_ENTRIES, 4);
        let (_t, f) = c.write();
        // The list itself gives e1 again after the error.
        let raw: Vec<Option<u64>> = f.all_entries_rev().map(Result::ok).collect();
        assert_eq!(raw, [Some(e1), None, Some(e1), Some(e0)]);
        let mut driver = Driver::one(f.all_entries_rev());
        let got: Vec<Option<u64>> = std::iter::from_fn(|| driver.next())
            .map(|r| r.ok().map(|(off, ())| off))
            .collect();
        assert_eq!(got, [Some(e1), None, Some(e0)]);
        let merged: Vec<Option<u64>> = union(vec![Box::new(
            f.all_entries_rev().map(|r| r.map(|off| (off, ()))),
        )])
        .map(|r| r.ok().map(|(off, ())| off))
        .collect();
        assert_eq!(got, merged);
    });
}

/// A walk back to a cursor far from the tail seeks: after
/// `SEEK_AFTER` matching entries skipped, it drops the rest of the
/// newer end of its list by a bisect, and gives what it gave without
/// the seek. Fewer to skip, or a cursor of another seqnum id, and it
/// reads each entry as before. Counted by the steps asked, one per
/// matching entry read.
#[test]
fn a_walk_far_back_seeks_past_what_it_would_skip() {
    each_format(|format| {
        let (mut c, l) = crafted::journal_in(format, 300);
        let (_t, f) = c.write();
        let files = [f];
        let cursor = |i: usize| location(&files[0], &files[0].entry(l.entries[i]).expect("entry"));
        let boots = BootOrder::none();
        // A single unfiltered walk skips `union`'s `kmerge_by` lookahead
        // (0 extra steps); a filtered walk with `reread` extras merges
        // two streams, so `kmerge_by` reads ahead (2 extra steps).
        for (groups, ahead) in [(Vec::new(), 0), (u_is_x(), 2)] {
            // The steps asked until the first match: 64 skipped, then
            // the seek, then the cursor's own entry for `Before`.
            for (at, before, steps) in [
                (250, true, 51),
                (237, true, 64),
                (236, true, 65),
                (235, true, 66),
                (100, true, 66),
                (100, false, 65),
                (2, true, 66),
            ] {
                let c = cursor(at);
                let asked = Cell::new(0);
                let step = |l: &Cursor| {
                    asked.set(asked.get() + 1);
                    let o = l.order(&c, &boots);
                    if o.is_lt() || (!before && o.is_eq()) {
                        Step::Take
                    } else {
                        Step::Skip
                    }
                };
                let mut errors = ReadErrors::default();
                let (mut walks, _) = walks(&files, &groups, step, Some(&c), &mut errors);
                let first = walks[0].next().map(|r| r.expect("a match").offset);
                let wanted = if before { at - 1 } else { at };
                assert_eq!(first, Some(l.entries[wanted]), "{at} {before}");
                assert_eq!(asked.get(), steps + ahead, "{at} {before} {groups:?}");
                let rest: Vec<u64> = walks[0]
                    .by_ref()
                    .map(|r| r.expect("a match").offset)
                    .collect();
                let older: Vec<u64> = l.entries[..wanted].iter().rev().copied().collect();
                assert_eq!(rest, older);
                assert!(errors.is_empty());
            }
            // Another seqnum id's cursor: walked entry by entry.
            let mut other = cursor(100);
            other.seqnum_id = [9; 16];
            let asked = Cell::new(0);
            let step = |l: &Cursor| {
                asked.set(asked.get() + 1);
                if l.order(&other, &boots).is_lt() {
                    Step::Take
                } else {
                    Step::Skip
                }
            };
            let mut errors = ReadErrors::default();
            let (mut walks, _) = walks(&files, &groups, step, Some(&other), &mut errors);
            let first = walks[0].next().map(|r| r.expect("a match").offset);
            assert_eq!(first, Some(l.entries[99]));
            assert_eq!(asked.get(), 201 + ahead);
        }
    });
}

/// One unreadable entry is skipped and reported; the entries on both
/// sides of it are still shown, unfiltered and through a match.
#[test]
fn an_unreadable_entry_is_skipped_not_the_file() {
    let (mut c, l) = crafted::journal(5);
    c.set(l.entries[2] + O_SIZE, 0);
    let (t, _f) = c.write();
    for filter in [Vec::new(), u_is_x()] {
        let mut j = one(t.path());
        let got = j.tail(&filter, 10, None);
        assert_eq!(messages(&got), ["m0", "m1", "m3", "m4"], "{filter:?}");
        assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
    }
}

/// The last N are still N when one in the way can't be read.
#[test]
fn an_unreadable_entry_does_not_count_against_n() {
    let (mut c, l) = crafted::journal(5);
    c.set(l.entries[3] + O_SIZE, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    assert_eq!(messages(&j.tail(&u_is_x(), 2, None)), ["m2", "m4"]);
}

/// An entry whose fields can't be read is dropped whole, as
/// journalctl drops it (`output_json` on -EBADMSG), and reported.
#[test]
fn an_entry_with_an_unreadable_field_is_dropped_and_reported() {
    let (mut c, l) = crafted::journal(4);
    c.set(l.messages[1] + O_SIZE, 8);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let got = j.tail(&[], 10, None);
    assert_eq!(messages(&got), ["m0", "m2", "m3"]);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
    assert!(
        texts(&j.errors)[0].contains("entry 2's fields: "),
        "{:?}",
        texts(&j.errors)
    );
}

/// A cut-off file shows what lies before the cut.
#[test]
fn a_truncated_file_shows_the_entries_before_the_cut() {
    let (mut c, l) = crafted::journal(6);
    let (t, _f) = c.write();
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path())
        .expect("open")
        .set_len(l.entries[4] + 8)
        .expect("truncate");
    let mut j = one(t.path());
    let got = j.tail(&u_is_x(), 10, None);
    assert_eq!(messages(&got), ["m0", "m1", "m2", "m3"]);
    assert_eq!(j.errors.shown.len(), 2, "{:?}", texts(&j.errors));
}

/// A broken lookup leaves out its group only: the other group of the
/// filter still matches.
#[test]
fn a_failed_lookup_leaves_the_other_groups() {
    let (mut c, l) = crafted::journal(3);
    // The bucket chain U=x sits in now loops back on itself.
    c.set(l.shared + D_NEXT_HASH, l.shared);
    let (t, _f) = c.write();
    let filter = vec![
        vec![vec![b"U=x".to_vec()]],
        vec![vec![b"MESSAGE=m1".to_vec()]],
    ];
    let mut j = one(t.path());
    let got = j.tail(&filter, 10, None);
    assert!(messages(&got).contains(&"m1".to_string()));
    assert!(!j.errors.is_empty());
}

/// A file list that changed while the files were opened (a rotation)
/// is listed and opened again.
#[test]
fn a_list_that_changed_while_opening_is_opened_again() {
    let (mut c, _l) = crafted::journal(2);
    let (a, _f) = c.write();
    let (b, _g) = c.write();
    let listing = |paths: &[&Path]| Listing {
        paths: paths.iter().map(|p| p.to_path_buf()).collect(),
        errors: Vec::new(),
    };
    let mut lists = vec![
        listing(&[a.path(), b.path()]),
        listing(&[a.path(), b.path()]),
        listing(&[a.path()]),
    ];
    let mut errors = ReadErrors::default();
    let files = open_listed(
        || lists.pop().expect("listed at most 3 times"),
        &Opener::default(),
        crate::OUTPUT_DEFAULT,
        &mut errors,
    );
    assert_eq!(files.len(), 2);
    assert!(errors.is_empty(), "{:?}", texts(&errors));
}

/// Security audit (Task 11, M2): every file opened for a page or a
/// follow is bounded by its output limit from the start, before any
/// entry is read (a follow's start reads tails and walks back before
/// its first poll): an entry listing more items than that limit could
/// show is refused.
#[test]
fn opened_files_bound_their_entries_by_the_output_limit() {
    let mut c = Crafted::new();
    c.hash_table(1);
    let d = c.data(b"A=1");
    let e = c.entry(1, &[d; 3]);
    let (t, _f) = c.write();
    let held = std::mem::size_of::<crate::Field>();
    let open_within = |output| {
        let mut errors = ReadErrors::default();
        let listing = || Listing {
            paths: vec![t.path().to_path_buf()],
            errors: Vec::new(),
        };
        open_listed(listing, &Opener::default(), output, &mut errors)
    };
    let refused = open_within(3 * held - 1);
    let err = refused[0].entry(e).expect_err("over the bound");
    assert!(err.is_over_limit(), "{err}");
    assert_eq!(
        open_within(3 * held)[0]
            .entry(e)
            .expect("at the bound")
            .items
            .len(),
        3
    );
}

/// A list that changes at every listing is opened as last listed, and
/// that is reported.
#[test]
fn a_list_that_keeps_changing_is_reported() {
    let (mut c, _l) = crafted::journal(2);
    let (a, _f) = c.write();
    let mut calls = 0;
    let mut errors = ReadErrors::default();
    let files = open_listed(
        || {
            calls += 1;
            Listing {
                paths: vec![a.path().to_path_buf(); calls],
                errors: Vec::new(),
            }
        },
        &Opener::default(),
        crate::OUTPUT_DEFAULT,
        &mut errors,
    );
    assert_eq!((calls, files.len()), (4, 4));
    assert_eq!(
        texts(&errors),
        ["the journal's file list kept changing while it was opened; entries may be missing"]
    );
    assert!(errors.shown[0].path().is_none());
}

/// The errors of the listing that stood, and of opening its files, are
/// reported, outside the read errors' cap.
#[test]
fn listing_and_open_errors_are_reported() {
    let dir = tempfile::tempdir().expect("dir");
    let missing = dir.path().join("gone.journal");
    let mut errors = ReadErrors::default();
    for _ in 0..ReadErrors::SHOWN {
        errors.add(ReadError::of_page(ReadErrorKind::HeldLimit));
    }
    let files = open_listed(
        || Listing {
            paths: vec![missing.clone()],
            errors: vec![ReadError::of_page(ReadErrorKind::Corrupt("listed".into()))],
        },
        &Opener::default(),
        crate::OUTPUT_DEFAULT,
        &mut errors,
    );
    assert!(files.is_empty());
    let shown = texts(&errors);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert_eq!(shown[1], "listed");
    assert!(shown[2].ends_with("gone.journal: open"), "{shown:?}");
    assert_eq!(errors.omitted, 0);
}

/// Entry counts come from the file: an OR term whose values claim
/// counts that overflow when added still matches (found by the fuzz
/// harness: the sum overflowed, a panic with overflow checks on).
#[test]
fn entry_counts_that_overflow_when_added_still_match() {
    let (mut c, l) = crafted::journal(3);
    c.set(l.messages[0] + D_N_ENTRIES, u64::MAX);
    c.set(l.messages[1] + D_N_ENTRIES, u64::MAX);
    let (t, _f) = c.write();
    let filter = vec![vec![
        vec![b"MESSAGE=m0".to_vec(), b"MESSAGE=m1".to_vec()],
        vec![b"U=x".to_vec()],
    ]];
    let mut j = one(t.path());
    assert_eq!(messages(&j.tail(&filter, 10, None)), ["m0", "m1"]);
}

/// Many bad entries: each distinct error once, ten in full, then a
/// count, so a ruined file can't flood the output.
#[test]
fn errors_per_query_are_capped() {
    let (mut c, l) = crafted::journal(30);
    for (i, &e) in l.entries.iter().enumerate() {
        if i % 2 == 1 {
            c.set(e + O_SIZE, 0);
        }
    }
    let (t, _f) = c.write();
    let mut j = one(t.path());
    assert_eq!(j.tail(&[], 100, None).len(), 15);
    assert_eq!(
        j.errors.shown.len(),
        ReadErrors::SHOWN,
        "{:?}",
        texts(&j.errors)
    );
    assert_eq!(j.errors.omitted, 5);
}

/// A shared DATA object that decodes a long way and then fails is
/// decoded once, not once per entry listing it: the failure spends
/// the limit and is remembered. The entries that don't list it are
/// still shown.
#[test]
fn a_failing_shared_object_is_decoded_once() {
    let text = b"MESSAGE="
        .iter()
        .chain(&vec![b'z'; 99_992])
        .copied()
        .collect::<Vec<u8>>();
    // A zstd frame (a 128 KiB window, a 4-byte content size): a raw block
    // of the 100,000 bytes, then a block of the reserved type, so the
    // decoder gives part of the text and then fails.
    let mut zstd = vec![0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x38];
    zstd.extend_from_slice(&100_000u32.to_le_bytes());
    zstd.extend_from_slice(&(100_000u32 << 3).to_le_bytes()[..3]);
    zstd.extend_from_slice(&text);
    zstd.extend_from_slice(&[0x07, 0x00, 0x00]);
    let (mut c, layout) = crafted::journal(1);
    let bomb = c.data_raw(4, &zstd, crate::hash::jenkins64(&text));
    let mut odd = Vec::new();
    for i in 0..20u64 {
        let items = if i % 2 == 0 {
            vec![layout.messages[0]]
        } else {
            vec![layout.messages[0], bomb]
        };
        odd.push(c.entry(10 + i, &items));
    }
    c.set(H_N_ENTRIES, 21);
    let main = c.array(&[&layout.entries[..], &odd[..]].concat(), 21, 0);
    c.set(H_ENTRY_ARRAY_OFFSET, main);
    let (t, f) = c.write();
    let mut left = usize::MAX;
    assert!(f.data_payload_spending(bomb, &mut left).is_err());
    // The raw bytes read, and what was decoded before the failure.
    assert!(
        usize::MAX - left > zstd.len() + 32 * 1024,
        "spent {}",
        usize::MAX - left
    );
    let mut j = one(t.path());
    assert_eq!(j.tail(&[], 100, None).len(), 11);
    let shown = texts(&j.errors);
    let decoded = shown.iter().filter(|e| e.contains("zstd")).count();
    let remembered = shown.iter().filter(|e| e.contains("can't be read")).count();
    assert_eq!((decoded, remembered), (1, 1), "{shown:?}");
    assert!(
        j.errors.shown.iter().any(
            |e| matches!(e.kind(), ReadErrorKind::KnownBad(KnownBad { item }) if *item == bomb)
        )
    );
}

/// One page holds at most its payload limit: the newest entries that
/// fit are shown, the limit is reported, and the older ones are left
/// out. (A corrupt file can grow one DATA object shared by every
/// entry; without the limit, each record would hold a copy.)
#[test]
fn a_query_over_its_payload_limit_keeps_the_newest() {
    let (mut c, _l) = crafted::journal(10);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    // U=x is read once, each MESSAGE once (see per_record).
    j.payload_limit = per_record(3) + 5;
    let got = j.tail(&[], 10, None);
    assert_eq!(messages(&got), ["m7", "m8", "m9"]);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
    assert!(
        texts(&j.errors)[0].contains("output limit"),
        "{:?}",
        texts(&j.errors)
    );
    assert!(matches!(
        j.errors.shown[0].kind(),
        ReadErrorKind::OutputLimit { left_out: 7, .. }
    ));
}

/// Fields are read after the merge, newest first across files, so the
/// limit leaves out the oldest entries of the whole journal, not the
/// files listed last.
#[test]
fn the_output_limit_keeps_the_newest_across_files() {
    let (mut c, _l) = crafted::journal(4);
    let (older, _f) = c.write();
    let (mut c, l) = crafted::journal(4);
    for (i, &e) in l.entries.iter().enumerate() {
        c.set(e + 16, 100 + i as u64); // seqnum
        c.set(e + 32, 100 + i as u64); // monotonic, same boot
    }
    let (newer, _g) = c.write();
    let mut j = Opened::new(&[newer.path().to_path_buf(), older.path().to_path_buf()]);
    j.payload_limit = per_record(3);
    let got = j.tail(&[], 10, None);
    assert_eq!(got.len(), 3);
    assert!(got.iter().all(|r| r.cursor.seqnum >= 100), "{got:?}");
}

/// The entries held before the merge are bounded too.
#[test]
fn held_entries_are_bounded() {
    let (mut c, _l) = crafted::journal(10);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.held_limit = std::mem::size_of::<Candidate>() * 4;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["m6", "m7", "m8", "m9"]);
    assert!(
        texts(&j.errors).iter().any(|e| e.contains("held entries")),
        "{:?}",
        texts(&j.errors)
    );
}

/// A crafted journal: `crafted::journal(n)`'s entries, then one entry
/// per element of `extra` listing those DATA objects, all in the main
/// entry array.
fn with_entries(
    n: u64,
    extra: impl Fn(&mut crafted::Crafted) -> Vec<Vec<u64>>,
) -> crafted::Crafted {
    with_entries_in(Format::Regular, n, extra)
}

/// `with_entries`, in `format`.
fn with_entries_in(
    format: Format,
    n: u64,
    extra: impl Fn(&mut crafted::Crafted) -> Vec<Vec<u64>>,
) -> crafted::Crafted {
    let (mut c, l) = crafted::journal_in(format, n);
    let mut all = l.entries.clone();
    for (i, items) in extra(&mut c).into_iter().enumerate() {
        all.push(c.entry(100 + i as u64, &items));
    }
    let main = c.array(&all, all.len(), 0);
    c.set(H_N_ENTRIES, all.len() as u64);
    c.set(H_ENTRY_ARRAY_OFFSET, main);
    c
}

/// An entry of two 600-byte fields, over a 1000-byte limit: the first
/// field is read (and cached) before the second runs out.
fn oversized(c: &mut crafted::Crafted, i: u64) -> Vec<u64> {
    let a = c.data(format!("A{i}={}", "a".repeat(600)).as_bytes());
    let b = c.data(format!("B{i}={}", "b".repeat(600)).as_bytes());
    vec![a, b]
}

/// The tail's newest entry alone over the limit is reported and
/// skipped, and the older entries are shown, as a follow skips it
/// (Difference 5).
#[test]
fn a_tail_skips_a_newest_entry_larger_than_the_limit() {
    let mut c = with_entries(3, |c| vec![oversized(c, 0)]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["m0", "m1", "m2"]);
    assert!(
        texts(&j.errors)
            .iter()
            .any(|e| e.contains("larger than the output limit")),
        "{:?}",
        texts(&j.errors)
    );
    let e = &j.errors.shown[0];
    assert_eq!(e.path(), Some(t.path()));
    assert!(matches!(
        e.kind(),
        ReadErrorKind::TooLarge { limit: 1000, .. }
    ));
}

/// An entry over the limit after others were read still ends the tail
/// there, with no gap: only an entry read with the limit whole is
/// skipped.
#[test]
fn a_tail_still_stops_at_a_later_entry_over_the_limit() {
    let mut c = with_entries(3, |c| {
        let m = c.data(b"MESSAGE=newest");
        vec![oversized(c, 0), vec![m]]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["newest"]);
    assert!(
        texts(&j.errors)
            .iter()
            .any(|e| e.contains("older entries left out")),
        "{:?}",
        texts(&j.errors)
    );
}

/// Skipping a newest entry over the limit empties the cache of what
/// it read: the entries after it read their objects afresh, within the
/// whole limit again, and an object it shares with them isn't taken as
/// already read.
#[test]
fn a_skipped_entry_leaves_the_limit_whole() {
    let mut c = with_entries(0, |c| {
        let shared = c.data(format!("S={}", "s".repeat(500)).as_bytes());
        let big = c.data(format!("B={}", "b".repeat(500)).as_bytes());
        let m = c.data(b"MESSAGE=older");
        vec![vec![shared, m], vec![shared, big]]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    // The shared object and the big one don't fit together; the shared
    // one, the message and two fields do.
    j.payload_limit = 900;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["older"]);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
}

/// `MESSAGE=` and 2,000 zeros, as `xz --format=xz --check=none
/// --lzma2=preset=6,dict=1MiB` writes it (journald's dictionary): 84
/// bytes stored, 2,008 decoded.
fn xz_expanding() -> Vec<u8> {
    hex::decode(concat!(
        "fd377a585a000000ff12d9410200210110000000a8708e86e007d7001a5d0026",
        "9146c0d19457e48ceb296e3f26df58d52f85436ee57c4c000000000000012ed8",
        "0f0000005594151fa8000afc020000000000595a",
    ))
    .expect("hex")
}

/// Entries sharing one object that decodes past the whole limit: the
/// newest is skipped after decoding it, and the others listing it are
/// skipped without decoding it again (their errors carry no `xz`); the
/// entries before them are shown.
#[test]
fn an_object_over_the_whole_limit_is_decoded_once() {
    let bytes = xz_expanding();
    let bomb = std::cell::Cell::new(0);
    let mut c = with_entries(2, |c| {
        bomb.set(c.data_raw(1, &bytes, 0));
        vec![vec![bomb.get()]; 3]
    });
    let (t, f) = c.write();
    // It decodes whole without a limit, and goes over 1000 bytes.
    let whole = f.data_payload(bomb.get()).expect("decodes");
    assert_eq!((whole.len(), &whole[..8]), (2008, &b"MESSAGE="[..]));
    let over = f
        .data_payload_spending(bomb.get(), &mut 1000)
        .expect_err("over");
    assert!(over.is_over_limit(), "{over}");
    let mut j = one(t.path());
    j.payload_limit = 1000;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["m0", "m1"]);
    let shown = texts(&j.errors);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(
        shown[0].contains("entry 102's fields: data 0x") && shown[0].contains(": xz: "),
        "{shown:?}"
    );
    for later in &shown[1..] {
        assert!(
            later.contains(" (read before): payload over its limit of 1000 bytes"),
            "{shown:?}"
        );
        // Not decoded again: no xz stage (the temp path can hold "xz").
        assert!(!later.contains(": xz: "), "{shown:?}");
    }
    assert!(j.errors.shown.iter().all(ReadError::is_too_large));
}

/// An object over only what an entry had left (its first field spent
/// part of the limit) isn't taken as too large: an older entry listing
/// it alone still reads it.
#[test]
fn an_object_over_what_was_left_still_reads_alone() {
    let mut c = with_entries(0, |c| {
        let b = c.data(format!("B={}", "b".repeat(600)).as_bytes());
        let a = c.data(format!("A={}", "a".repeat(600)).as_bytes());
        vec![vec![b], vec![a, b]]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    let got = j.tail(&[], 10, None);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].cursor.seqnum, 100);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
}

/// Entries listing a small field and then one object that decodes
/// past what the field leaves: the newest is skipped after decoding
/// it, and the others, which meet it with no more room, are skipped
/// without decoding it again; the entries before them are shown.
#[test]
fn an_object_over_what_was_left_is_decoded_once() {
    let bytes = xz_expanding();
    let mut c = with_entries(2, |c| {
        let small = c.data(b"S=s");
        let bomb = c.data_raw(1, &bytes, 0);
        vec![vec![small, bomb]; 3]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    assert_eq!(messages(&j.tail(&[], 10, None)), ["m0", "m1"]);
    let shown = texts(&j.errors);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(shown[0].contains(": xz: "), "{shown:?}");
    for later in &shown[1..] {
        assert!(later.contains(" (read before): payload over"), "{shown:?}");
        // Not decoded again: no xz stage (the temp path can hold "xz").
        assert!(!later.contains(": xz: "), "{shown:?}");
    }
    assert!(j.errors.shown.iter().all(ReadError::is_too_large));
}

/// An error between two copies of one offset (two values of a term
/// listing the same entry) doesn't let the second copy through.
#[test]
fn union_yields_an_offset_once_across_an_error() {
    let a: Stream<'_, ()> = Box::new(
        vec![
            Ok((9, ())),
            Err(ReadError::of_page(ReadErrorKind::HeldLimit)),
            Ok((5, ())),
        ]
        .into_iter(),
    );
    let b: Stream<'_, ()> = Box::new(vec![Ok((9, ())), Ok((5, ())), Ok((3, ()))].into_iter());
    let got: Vec<Option<u64>> = union(vec![a, b]).map(|r| r.ok().map(|x| x.0)).collect();
    assert_eq!(got, [Some(9), None, Some(5), Some(3)]);
}

/// Before a cursor: the page ends just before it, the cursor's entry
/// itself not shown; walking backwards skips the newer entries.
#[test]
fn before_a_cursor_gives_the_page_before_it() {
    each_format(before_a_cursor_gives_the_page_before_it_in);
}

fn before_a_cursor_gives_the_page_before_it_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 6);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&u_is_x(), 10, None);
    let at = all[4].cursor();
    assert_eq!(messages(&j.tail(&u_is_x(), 2, Some(&at))), ["m2", "m3"]);
    assert_eq!(
        messages(&j.tail(&[], 10, Some(&at))),
        ["m0", "m1", "m2", "m3"]
    );
    assert_eq!(messages(&j.tail(&[], 10, Some(&all[0].cursor()))), [""; 0]);
}

/// A chain of two arrays where the newer holds a stale slot naming an
/// older entry (Difference 17): the tail reports the array out of
/// order, leaves it there (Difference 10), and walks on past it to the
/// older array; a follow would stop the file.
#[test]
fn a_tail_walks_past_an_out_of_order_item() {
    each_format(a_tail_walks_past_an_out_of_order_item_in);
}

fn a_tail_walks_past_an_out_of_order_item_in(format: Format) {
    let mut c = Crafted::new_in(format);
    c.hash_table(7);
    let older = c.array(&[], 2, 0);
    let newer = c.array(&[], 4, 0);
    let mut e = Vec::new();
    for i in 0..5u64 {
        let m = c.data(format!("MESSAGE=m{i}").as_bytes());
        e.push(c.entry(i + 1, &[m]));
    }
    c.set(older + A_NEXT, newer);
    for (k, &item) in [e[0], e[1]].iter().enumerate() {
        c.set_array_item(older, k as u64, item);
    }
    // e[2]'s slot written again with a stale e[2]: e[3] is lost.
    for (k, &item) in [e[2], e[3], e[2], e[4]].iter().enumerate() {
        c.set_array_item(newer, k as u64, item);
    }
    c.set(H_N_ENTRIES, 6);
    c.set(H_ENTRY_ARRAY_OFFSET, older);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    assert_eq!(messages(&j.tail(&[], 10, None)), ["m0", "m1", "m2", "m4"]);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
    assert!(
        texts(&j.errors)[0].contains("is out of order"),
        "{:?}",
        texts(&j.errors)
    );
}

/// A chain of three arrays, `[e0, e1]`, `[e2, junk, e3]` and
/// `[e4, e5]`: the middle one holds a bogus item, a plausible offset
/// that names no entry. `high` puts it past every entry (a DATA object
/// written after them), else before them (`m0`'s DATA object).
fn chain_with_a_bogus_item(format: Format, high: bool) -> tempfile::NamedTempFile {
    let mut c = Crafted::new_in(format);
    c.hash_table(7);
    let arrays = [c.array(&[], 2, 0), c.array(&[], 3, 0), c.array(&[], 2, 0)];
    let (mut e, mut low) = (Vec::new(), 0);
    for i in 0..6u64 {
        let m = c.data(format!("MESSAGE=m{i}").as_bytes());
        if i == 0 {
            low = m;
        }
        e.push(c.entry(i + 1, &[m]));
    }
    let junk = if high { c.data(b"JUNK=1") } else { low };
    c.set(arrays[0] + A_NEXT, arrays[1]);
    c.set(arrays[1] + A_NEXT, arrays[2]);
    let items: [&[u64]; 3] = [&[e[0], e[1]], &[e[2], junk, e[3]], &[e[4], e[5]]];
    for (&array, items) in arrays.iter().zip(items) {
        for (k, &item) in items.iter().enumerate() {
            c.set_array_item(array, k as u64, item);
        }
    }
    // Seven items: the count covers the bogus one, as journald's
    // `n_entries` covered the slot.
    c.set(H_N_ENTRIES, 7);
    c.set(H_ENTRY_ARRAY_OFFSET, arrays[0]);
    c.file()
}

/// The forward page and the tail over one file with a bogus item:
/// each leaves the damaged array at the break as it meets it (from its
/// own side, so they lose a different entry there), reports it, and
/// walks on: both show every entry of the arrays either side.
fn after_and_tail(format: Format, high: bool) -> (Vec<String>, Vec<String>) {
    let t = chain_with_a_bogus_item(format, high);
    let mut j = one(t.path());
    let tail = messages(&j.tail(&[], 10, None));
    assert!(
        texts(&j.errors)
            .iter()
            .any(|m| m.contains("is out of order")),
        "{:?}",
        texts(&j.errors)
    );
    let mut j = one(t.path());
    let mut before = cursor(7, 0, 7, 0, 0);
    before.seqnum_id = j.files[0].header.seqnum_id;
    let after = messages(&j.page(&[], 10, &Position::After(before)).records);
    assert!(
        texts(&j.errors)
            .iter()
            .any(|m| m.contains("is out of order")),
        "{:?}",
        texts(&j.errors)
    );
    (after, tail)
}

/// A bogus item higher than every entry: going forward it makes each
/// later item look out of order unless the order check starts afresh
/// after the array it left (file-M1), as the backward walk's does.
#[test]
fn after_and_tail_walk_past_a_bogus_high_item() {
    each_format(after_and_tail_walk_past_a_bogus_high_item_in);
}

fn after_and_tail_walk_past_a_bogus_high_item_in(format: Format) {
    let (after, tail) = after_and_tail(format, true);
    assert_eq!(after, strs(&["m0", "m1", "m2", "m4", "m5"]));
    assert_eq!(tail, strs(&["m0", "m1", "m3", "m4", "m5"]));
    // From a cursor just before the damaged array: the page starts
    // inside the chain (an offset bisect), not at its head.
    let t = chain_with_a_bogus_item(format, true);
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    assert_eq!(messages(&all[1..2]), ["m1"]);
    let pg = j.page(&[], 10, &Position::After(all[1].cursor()));
    assert_eq!(messages(&pg.records), ["m2", "m4", "m5"]);
}

/// A bogus item lower than every entry: going backward it makes each
/// older item look out of order unless the order check starts afresh
/// after the array it left.
#[test]
fn after_and_tail_walk_past_a_bogus_low_item() {
    each_format(after_and_tail_walk_past_a_bogus_low_item_in);
}

fn after_and_tail_walk_past_a_bogus_low_item_in(format: Format) {
    let (after, tail) = after_and_tail(format, false);
    assert_eq!(after, strs(&["m0", "m1", "m2", "m4", "m5"]));
    assert_eq!(tail, strs(&["m0", "m1", "m3", "m4", "m5"]));
}

/// Difference 19, a damaged array: a chain of three arrays, `[e0, e1]`,
/// `[e2, e3, junk, e4, e5]` and `[e6, e7]`, the junk item at the
/// middle array's midpoint naming `m0`'s DATA object (as Checkpoint B's
/// probe damaged a 249-written file). A forward page from a cursor past
/// it, e4's or e5's, bisects onto the junk item: sb reports it and shows
/// nothing, as journalctl 249, 255 and 259 show nothing after such a
/// cursor (they leave the file out). The tail walks back past it and
/// reports it; the junk offset lies below every entry's, so the
/// middle array is out of order there and left (e2 and e3 with it).
#[test]
fn a_forward_page_past_a_damaged_item_shows_nothing_and_reports_it() {
    each_format(a_forward_page_past_a_damaged_item_shows_nothing_and_reports_it_in);
}

fn a_forward_page_past_a_damaged_item_shows_nothing_and_reports_it_in(format: Format) {
    let mut c = Crafted::new_in(format);
    c.hash_table(7);
    let arrays = [c.array(&[], 2, 0), c.array(&[], 5, 0), c.array(&[], 2, 0)];
    let mut e = Vec::new();
    let mut junk = 0;
    for i in 0..8u64 {
        let m = c.data(format!("MESSAGE=m{i}").as_bytes());
        if i == 0 {
            junk = m;
        }
        e.push(c.entry(i + 1, &[m]));
    }
    c.set(arrays[0] + A_NEXT, arrays[1]);
    c.set(arrays[1] + A_NEXT, arrays[2]);
    let items: [&[u64]; 3] = [
        &[e[0], e[1]],
        &[e[2], e[3], junk, e[4], e[5]],
        &[e[6], e[7]],
    ];
    for (&array, items) in arrays.iter().zip(items) {
        for (k, &item) in items.iter().enumerate() {
            c.set_array_item(array, k as u64, item);
        }
    }
    // Nine items: the count covers the junk one.
    c.set(H_N_ENTRIES, 9);
    c.set(H_ENTRY_ARRAY_OFFSET, arrays[0]);
    let t = c.file();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    assert_eq!(messages(&all), ["m0", "m1", "m4", "m5", "m6", "m7"]);
    let errors = texts(&j.errors);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("is type 1, wanted 3"), "{errors:?}");
    assert!(errors[1].contains("is out of order"), "{errors:?}");
    for past in &all[2..4] {
        let mut j = one(t.path());
        let pg = j.page(&[], 10, &Position::After(past.cursor()));
        assert_eq!(messages(&pg.records), [""; 0], "{:?}", past.cursor());
        let errors = texts(&j.errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("is type 1, wanted 3"), "{errors:?}");
    }
}

/// An entry journald was cut off from linking into its DATA objects'
/// lists, then wrote again whole (Difference 12): it carries `U=x`
/// among its items but isn't in that object's list, so the tail
/// matching `U=x` shows the written-again copy only, as journalctl's
/// match does.
#[test]
fn a_tail_shows_one_copy_of_an_entry_cut_off_while_linking() {
    each_format(a_tail_shows_one_copy_of_an_entry_cut_off_while_linking_in);
}

fn a_tail_shows_one_copy_of_an_entry_cut_off_while_linking_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 2);
    let again = c.data(b"MESSAGE=again");
    // The cut-off copy: in the file's list, in no DATA object's.
    let cut = c.entry(3, &[l.shared, again]);
    let whole = c.entry(4, &[l.shared, again]);
    let main = c.array(&[l.entries[0], l.entries[1], cut, whole], 4, 0);
    let shared = c.array(&[l.entries[1], whole], 2, 0);
    c.set(l.shared + D_ENTRY_ARRAY, shared);
    c.set_tail(l.shared, shared, 2);
    c.set(l.shared + D_N_ENTRIES, 3);
    c.set(again + D_ENTRY_OFFSET, whole);
    c.set(again + D_N_ENTRIES, 1);
    c.set(H_N_ENTRIES, 4);
    c.set(H_ENTRY_ARRAY_OFFSET, main);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let got = j.tail(&u_is_x(), 10, None);
    assert_eq!(messages(&got), ["m0", "m1", "again"]);
    assert_eq!(got[2].cursor().seqnum, 4);
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
    // Unfiltered, the file's own list holds both.
    assert_eq!(
        messages(&j.tail(&[], 10, None)),
        ["m0", "m1", "again", "again"]
    );
}

/// A term's several values (`or` of one field) drive through the union
/// of their lists, each entry once, and the other terms must all hold.
#[test]
fn a_group_is_an_and_of_terms_each_an_or() {
    let (mut c, _l) = crafted::journal(4);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let both = vec![vec![
        vec![
            b"MESSAGE=m1".to_vec(),
            b"MESSAGE=m3".to_vec(),
            b"MESSAGE=m3".to_vec(),
        ],
        vec![b"U=x".to_vec()],
    ]];
    assert_eq!(messages(&j.tail(&both, 10, None)), ["m1", "m3"]);
    let none = vec![vec![
        vec![b"MESSAGE=m1".to_vec()],
        vec![b"MESSAGE=m2".to_vec()],
    ]];
    assert!(j.tail(&none, 10, None).is_empty());
    let absent = vec![vec![vec![b"MESSAGE=nowhere".to_vec()]]];
    assert!(j.tail(&absent, 10, None).is_empty());
    let groups = vec![
        vec![vec![b"MESSAGE=m0".to_vec()]],
        vec![vec![b"MESSAGE=m2".to_vec()]],
        vec![vec![b"MESSAGE=m0".to_vec()]],
    ];
    assert_eq!(messages(&j.tail(&groups, 10, None)), ["m0", "m2"]);
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// The driver is the term with the fewest entries: a walk driven from
/// `MESSAGE=m1` (one entry) reads that entry only, not the shared
/// object's list, even when its other term is listed first.
#[test]
fn the_rarest_term_drives_the_walk() {
    let (mut c, l) = crafted::journal(4);
    // The shared object's list is broken: driving from it would fail.
    c.set(l.shared + D_ENTRY_ARRAY, 8);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let group = vec![vec![vec![b"U=x".to_vec()], vec![b"MESSAGE=m1".to_vec()]]];
    assert_eq!(messages(&j.tail(&group, 10, None)), ["m1"]);
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A payload without `=` isn't a field: left out of the record, the
/// rest of it read.
#[test]
fn a_payload_without_an_equals_sign_is_left_out() {
    let mut c = with_entries(0, |c| {
        let bare = c.data(b"NOEQUALS");
        let m = c.data(b"MESSAGE=kept");
        vec![vec![bare, m]]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let got = j.tail(&[], 10, None);
    assert_eq!(got[0].fields().count(), 1);
    assert_eq!(messages(&got), ["kept"]);
}

/// Directory listings: the journal files of the directory, sorted,
/// then each machine-id subdirectory's; other names and other
/// subdirectories are left out. A missing local root adds nothing; a
/// directory that can't be listed is reported.
#[test]
fn listings_find_journal_files() {
    let dir = tempfile::tempdir().expect("dir");
    let d = dir.path();
    let mid = "0123456789abcdef0123456789abcdef";
    for sub in [mid, "short", "fedcba9876543210fedcba9876543210"] {
        std::fs::create_dir(d.join(sub)).expect("subdir");
    }
    for name in [
        "b.journal",
        "a.journal~",
        "c.txt",
        "short/x.journal",
        &format!("{mid}/system.journal"),
        &format!("{mid}/notes"),
        "fedcba9876543210fedcba9876543210/user.journal",
    ] {
        std::fs::write(d.join(name), b"").expect("file");
    }
    // A file with a machine id's length is not a directory.
    std::fs::write(d.join("ffffffffffffffffffffffffffffffff"), b"").expect("file");
    let mut out = Listing::default();
    directory_files(d, &mut out);
    let names: Vec<String> = out
        .paths
        .iter()
        .map(|p| p.strip_prefix(d).expect("inside").display().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "a.journal~".to_string(),
            "b.journal".to_string(),
            format!("{mid}/system.journal"),
            "fedcba9876543210fedcba9876543210/user.journal".to_string(),
        ]
    );
    assert!(out.errors.is_empty());

    let mut out = Listing::default();
    journal_files_in(&d.join("none"), true, &mut out);
    assert!(out.paths.is_empty() && out.errors.is_empty());
    journal_files_in(&d.join("none"), false, &mut out);
    journal_files_in(&d.join("c.txt"), true, &mut out);
    directory_files(&d.join("none"), &mut out);
    let failed: Vec<String> = out.errors.iter().map(ToString::to_string).collect();
    assert_eq!(failed.len(), 3, "{failed:?}");
    assert!(failed.iter().all(|e| e.contains(": list the directory")));
    assert_eq!(out.paths, Vec::<PathBuf>::new());
}

/// A journal file's name that can't be stat'ed (here a dangling
/// symlink) is listed, so its open reports it (a symlink, not followed:
/// Difference 4); another name that can't be stat'ed adds nothing, and
/// neither does a directory named like a journal file.
#[test]
fn a_dangling_journal_file_is_listed_for_its_open_to_report() {
    let dir = tempfile::tempdir().expect("dir");
    let d = dir.path();
    std::os::unix::fs::symlink(d.join("gone"), d.join("dangling.journal")).expect("link");
    std::os::unix::fs::symlink(d.join("gone"), d.join("0123456789abcdef0123456789abcdef"))
        .expect("link");
    std::fs::create_dir(d.join("dir.journal")).expect("dir");
    let mut out = Listing::default();
    directory_files(d, &mut out);
    assert_eq!(out.paths, [d.join("dangling.journal")]);
    assert!(out.errors.is_empty());
    let mut errors = ReadErrors::default();
    let files = open_listed(
        || {
            let mut out = Listing::default();
            directory_files(d, &mut out);
            out
        },
        &Opener::default(),
        crate::OUTPUT_DEFAULT,
        &mut errors,
    );
    assert!(files.is_empty());
    assert_eq!(
        texts(&errors),
        [format!(
            "{}: a symlink, not followed (only directories are)",
            d.join("dangling.journal").display()
        )]
    );
}

/// A journal file's name that is a symlink is listed whatever it points
/// at (a FIFO, a directory), so its open reports it (Difference 4),
/// never dropped silently; a FIFO itself isn't listed, as sd-journal's
/// `dirent_is_journal_file` takes only regular files and symlinks.
#[test]
fn a_symlinked_journal_name_is_listed_whatever_it_names() {
    let dir = tempfile::tempdir().expect("dir");
    let d = dir.path();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        d.join("fifo.journal"),
        rustix::fs::Mode::RUSR,
    )
    .expect("mkfifo");
    std::fs::create_dir(d.join("sub")).expect("dir");
    std::os::unix::fs::symlink(d.join("fifo.journal"), d.join("to-fifo.journal")).expect("link");
    std::os::unix::fs::symlink(d.join("sub"), d.join("to-dir.journal")).expect("link");
    let mut out = Listing::default();
    journal_files_in(d, false, &mut out);
    assert_eq!(
        out.paths,
        [d.join("to-dir.journal"), d.join("to-fifo.journal")]
    );
    let mut errors = ReadErrors::default();
    let files = open_listed(
        || {
            let mut out = Listing::default();
            journal_files_in(d, false, &mut out);
            out
        },
        &Opener::default(),
        crate::OUTPUT_DEFAULT,
        &mut errors,
    );
    assert!(files.is_empty());
    assert!(
        errors.shown.iter().all(ReadError::is_symlink),
        "{:?}",
        texts(&errors)
    );
    assert_eq!(errors.shown.len(), 2);
}

/// A journal file whose name isn't UTF-8 is still listed (names are
/// compared as bytes, as sd-journal compares them).
#[test]
fn a_name_that_is_not_utf8_is_listed() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().expect("dir");
    let name = OsStr::from_bytes(b"\xffuser.journal");
    std::fs::write(dir.path().join(name), b"").expect("file");
    let mut out = Listing::default();
    journal_files_in(dir.path(), false, &mut out);
    assert_eq!(out.paths, [dir.path().join(name)]);
}

/// The prototype's `Journal::open` reported an unreadable file and kept
/// the others: a file that isn't a journal is its own error.
#[test]
fn a_file_that_fails_to_open_is_its_own_error() {
    let (mut c, _l) = crafted::journal(2);
    let (good, _f) = c.write();
    let bad = tempfile::NamedTempFile::new().expect("temp");
    let j = Opened::new(&[bad.path().to_path_buf(), good.path().to_path_buf()]);
    assert_eq!(j.files.len(), 1);
    assert_eq!(j.errors.shown.len(), 1);
    assert_eq!(j.errors.shown[0].path(), Some(bad.path()));
}

/// A page's messages and its two flags.
fn paged(pg: &Paged) -> (Vec<String>, bool, bool) {
    (messages(&pg.records), pg.more_older, pg.more_newer)
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(ToString::to_string).collect()
}

/// A forward page: the `n` entries just after the cursor, oldest
/// first, the cursor's own entry not shown; both flags exact at either
/// end.
#[test]
fn after_a_cursor_gives_the_page_after_it() {
    each_format(after_a_cursor_gives_the_page_after_it_in);
}

fn after_a_cursor_gives_the_page_after_it_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 6);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&u_is_x(), 10, None);
    let after =
        |j: &mut Opened, i: usize, n| j.page(&u_is_x(), n, &Position::After(all[i].cursor()));
    assert_eq!(
        paged(&after(&mut j, 1, 2)),
        (strs(&["m2", "m3"]), true, true)
    );
    assert_eq!(
        paged(&after(&mut j, 3, 10)),
        (strs(&["m4", "m5"]), true, false)
    );
    assert_eq!(
        paged(&after(&mut j, 3, 2)),
        (strs(&["m4", "m5"]), true, false)
    );
    // At the newest: nothing after, the cursor's entry before.
    assert_eq!(paged(&after(&mut j, 5, 10)), (Vec::new(), true, false));
    // Unfiltered too.
    let pg = j.page(&[], 3, &Position::After(all[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m1", "m2", "m3"]), true, true));
    // From before the first entry: nothing older.
    let mut first = all[0].cursor();
    first.seqnum = 0;
    let pg = j.page(&u_is_x(), 2, &Position::After(first));
    assert_eq!(paged(&pg), (strs(&["m0", "m1"]), false, true));
    // None asked for: still whether entries lie on each side.
    assert_eq!(paged(&after(&mut j, 2, 0)), (Vec::new(), true, true));
    assert_eq!(paged(&after(&mut j, 5, 0)), (Vec::new(), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// The tail's and a page back's flags at both ends; `n` of 0 says
/// whether anything lies on each side.
#[test]
fn tail_and_before_flags_are_exact() {
    each_format(tail_and_before_flags_are_exact_in);
}

fn tail_and_before_flags_are_exact_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 5);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let tail = |j: &mut Opened, n| paged(&j.page(&u_is_x(), n, &Position::Tail));
    assert_eq!(tail(&mut j, 2), (strs(&["m3", "m4"]), true, false));
    assert!(!tail(&mut j, 5).1);
    assert!(!tail(&mut j, 10).1);
    assert_eq!(tail(&mut j, 0), (Vec::new(), true, false));
    let all = j.tail(&u_is_x(), 10, None);
    let before = |j: &mut Opened, i: usize, n| {
        paged(&j.page(&u_is_x(), n, &Position::Before(all[i].cursor())))
    };
    assert_eq!(before(&mut j, 2, 2), (strs(&["m0", "m1"]), false, true));
    assert_eq!(before(&mut j, 2, 1), (strs(&["m1"]), true, true));
    assert_eq!(before(&mut j, 0, 10), (Vec::new(), false, true));
    assert_eq!(before(&mut j, 3, 0), (Vec::new(), true, true));
    // Nothing matches: nothing on either side.
    let none = vec![vec![vec![b"U=nothing".to_vec()]]];
    for at in [
        Position::Tail,
        Position::Before(all[2].cursor()),
        Position::After(all[2].cursor()),
    ] {
        assert_eq!(
            paged(&j.page(&none, 10, &at)),
            (Vec::new(), false, false),
            "{at:?}"
        );
    }
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// The flags are about *matching* entries: the raw entry next to the
/// page doesn't match, one beyond it does (and, when none does, the
/// flag is off). `A=1` is on m0, m2, m4 and m6.
#[test]
fn the_flags_look_past_entries_that_do_not_match() {
    each_format(the_flags_look_past_entries_that_do_not_match_in);
}

fn the_flags_look_past_entries_that_do_not_match_in(format: Format) {
    let with_a: &[&[u8]] = &[b"A=1"];
    let (mut c, _e) =
        crafted::journal_of_in(format, &[with_a, &[], with_a, &[], with_a, &[], with_a]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let q = vec![vec![vec![b"A=1".to_vec()]]];
    let all = j.tail(&q, 10, None);
    assert_eq!(messages(&all), ["m0", "m2", "m4", "m6"]);
    let page = |j: &mut Opened, n, at: Position| paged(&j.page(&q, n, &at));
    assert_eq!(
        page(&mut j, 2, Position::Tail),
        (strs(&["m4", "m6"]), true, false)
    );
    let at = |i: usize| all[i].cursor();
    assert_eq!(
        page(&mut j, 1, Position::Before(at(2))),
        (strs(&["m2"]), true, true)
    );
    assert_eq!(
        page(&mut j, 1, Position::After(at(1))),
        (strs(&["m4"]), true, true)
    );
    assert_eq!(
        page(&mut j, 1, Position::After(at(2))),
        (strs(&["m6"]), true, false)
    );
    assert_eq!(
        page(&mut j, 1, Position::Before(at(1))),
        (strs(&["m0"]), false, true)
    );
    // Two terms: the walk is driven by `B=1`'s entries, of which m3
    // lacks `C=1`; m1 has both.
    let both: &[&[u8]] = &[b"B=1", b"C=1"];
    let (mut c, _e) =
        crafted::journal_of_in(format, &[&[b"C=1"], both, &[b"C=1"], &[b"B=1"], both]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let q = vec![vec![vec![b"B=1".to_vec()], vec![b"C=1".to_vec()]]];
    let pg = j.page(&q, 1, &Position::Tail);
    assert_eq!(paged(&pg), (strs(&["m4"]), true, false));
    let pg = j.page(&q, 1, &Position::Before(pg.records[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m1"]), false, true));
    let pg = j.page(&q, 1, &Position::After(pg.records[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// Of the entries the page chose but couldn't show, the output limit's
/// left-out older ones count as beyond it, a page from there meets them
/// again; a newest entry too large to show, and an unreadable one on a
/// page that shows nothing, were reached and reported, and don't: the
/// page's chosen cursors step past them (page-M1, page-M2).
#[test]
fn entries_chosen_but_not_shown_set_the_flags() {
    each_format(entries_chosen_but_not_shown_set_the_flags_in);
}

fn entries_chosen_but_not_shown_set_the_flags_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 10);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = per_record_in(format, 3) + 5;
    let pg = j.page(&[], 10, &Position::Tail);
    assert_eq!(paged(&pg), (strs(&["m7", "m8", "m9"]), true, false));
    // The left-out ones weren't reached: the oldest chosen is the
    // oldest shown, so a page back from it meets them.
    assert_eq!(pg.oldest_chosen, Some(pg.records[0].cursor()));

    let mut c = with_entries_in(format, 3, |c| vec![oversized(c, 0)]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    let pg = j.page(&[], 10, &Position::Tail);
    assert_eq!(paged(&pg), (strs(&["m0", "m1", "m2"]), false, false));

    let (mut c, l) = crafted::journal_in(format, 1);
    c.set(l.messages[0] + O_SIZE, 8);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    assert_eq!(
        paged(&j.page(&[], 10, &Position::Tail)),
        (Vec::new(), false, false)
    );
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
}

/// page-M1: a page whose chosen entries all fail to decode shows
/// nothing, but exposes the cursors of the oldest and newest it chose;
/// `Before` and `After` from them step past those entries.
#[test]
fn a_page_of_unreadable_entries_can_be_paged_past() {
    each_format(a_page_of_unreadable_entries_can_be_paged_past_in);
}

fn a_page_of_unreadable_entries_can_be_paged_past_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    let (t, _f) = c.write();
    let all = one(t.path()).tail(&[], 10, None);
    // m3 to m5 unreadable: their MESSAGE objects cut short.
    for &m in &l.messages[3..6] {
        c.set(m + O_SIZE, 8);
    }
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let pg = j.page(&[], 3, &Position::Tail);
    assert!(pg.records.is_empty());
    assert_eq!(
        (pg.oldest_chosen, pg.newest_chosen),
        (Some(all[3].cursor()), Some(all[5].cursor()))
    );
    let back = j.page(&[], 3, &Position::Before(pg.oldest_chosen.expect("chosen")));
    assert_eq!(paged(&back), (strs(&["m0", "m1", "m2"]), false, true));
    let on = j.page(&[], 3, &Position::After(pg.newest_chosen.expect("chosen")));
    assert_eq!(paged(&on), (Vec::new(), true, false));
    assert_eq!(on.newest_chosen, None);
    assert_eq!(j.errors.shown.len(), 3, "{:?}", texts(&j.errors));
}

/// page-M1 going forward: a forward page whose entries all fail to
/// decode goes on from its `newest_chosen`.
#[test]
fn a_forward_page_of_unreadable_entries_can_be_paged_past() {
    each_format(a_forward_page_of_unreadable_entries_can_be_paged_past_in);
}

fn a_forward_page_of_unreadable_entries_can_be_paged_past_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    let (t, _f) = c.write();
    let all = one(t.path()).tail(&[], 10, None);
    for &m in &l.messages[1..3] {
        c.set(m + O_SIZE, 8);
    }
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let pg = j.page(&[], 2, &Position::After(all[0].cursor()));
    assert!(pg.records.is_empty());
    assert_eq!(
        (pg.oldest_chosen, pg.newest_chosen),
        (Some(all[1].cursor()), Some(all[2].cursor()))
    );
    let on = j.page(&[], 2, &Position::After(pg.newest_chosen.expect("chosen")));
    assert_eq!(paged(&on), (strs(&["m3", "m4"]), true, true));
}

/// page-M2: at a tail whose newest entry can't be shown (too large),
/// `After(newest_chosen)` finds nothing newer, so a viewer reaches the
/// tail and can follow.
#[test]
fn after_the_newest_chosen_at_a_tail_it_cant_show_is_the_end() {
    each_format(after_the_newest_chosen_at_a_tail_it_cant_show_is_the_end_in);
}

fn after_the_newest_chosen_at_a_tail_it_cant_show_is_the_end_in(format: Format) {
    let mut c = with_entries_in(format, 3, |c| vec![oversized(c, 0)]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    j.payload_limit = 1000;
    let pg = j.page(&[], 10, &Position::Tail);
    assert_eq!(messages(&pg.records), strs(&["m0", "m1", "m2"]));
    let newest = pg.newest_chosen.expect("chosen");
    assert_ne!(Some(newest), pg.records.last().map(Record::cursor));
    let on = j.page(&[], 10, &Position::After(newest));
    assert_eq!(paged(&on), (Vec::new(), true, false));
}

/// A forward page under the output limit keeps the entries next to the
/// cursor and leaves out the newer ones, reported and flagged, so the
/// next forward page goes on from the last one shown with no gap.
#[test]
fn a_forward_page_over_the_output_limit_leaves_out_the_newer_end() {
    each_format(a_forward_page_over_the_output_limit_leaves_out_the_newer_end_in);
}

fn a_forward_page_over_the_output_limit_leaves_out_the_newer_end_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 10);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&u_is_x(), 10, None);
    j.payload_limit = per_record_in(format, 3) + 5;
    let pg = j.page(&u_is_x(), 10, &Position::After(all[1].cursor()));
    assert_eq!(paged(&pg), (strs(&["m2", "m3", "m4"]), true, true));
    assert!(
        matches!(
            j.errors.shown[..],
            [ReadError {
                kind: ReadErrorKind::OutputLimitNewer { left_out: 5, .. },
                ..
            }]
        ),
        "{:?}",
        texts(&j.errors)
    );
    assert_eq!(
        texts(&j.errors),
        [format!(
            "output limit of {} bytes reached; 5 newer entries left out",
            per_record_in(format, 3) + 5
        )]
    );
    // The left-out ones weren't reached: the newest chosen is the
    // newest shown, so a page on from it meets them.
    assert_eq!(pg.newest_chosen, Some(pg.records[2].cursor()));
    let next = j.page(&u_is_x(), 10, &Position::After(pg.records[2].cursor()));
    assert_eq!(messages(&next.records), ["m5", "m6", "m7"]);
    // An oldest entry alone over the whole limit is skipped, as the
    // tail's newest is, and isn't older than the page: it was reached
    // and reported.
    let mut c = with_entries_in(format, 0, |c| {
        let m = c.data(b"MESSAGE=newer");
        vec![oversized(c, 0), vec![m]]
    });
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let mut before_all = j.tail(&[], 10, None)[0].cursor();
    before_all.seqnum = 0;
    j.payload_limit = 1000;
    let pg = j.page(&[], 10, &Position::After(before_all));
    assert_eq!(paged(&pg), (strs(&["newer"]), false, false));
    assert!(matches!(
        j.errors.shown[0].kind(),
        ReadErrorKind::TooLarge { limit: 1000, .. }
    ));
}

/// The held limit leaves out older entries of a tail, reported and
/// flagged; a forward page holds as many, the newer ones reported and
/// flagged. A forward page of fewer than the limit reports nothing.
#[test]
fn the_held_limit_sets_the_flags() {
    each_format(the_held_limit_sets_the_flags_in);
}

fn the_held_limit_sets_the_flags_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 10);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    j.held_limit = std::mem::size_of::<Candidate>() * 4;
    let pg = j.page(&[], 10, &Position::Tail);
    assert_eq!(paged(&pg), (strs(&["m6", "m7", "m8", "m9"]), true, false));
    assert_eq!(
        texts(&j.errors),
        ["limit of held entries reached; older entries left out"]
    );
    let mut j = one(t.path());
    j.held_limit = std::mem::size_of::<Candidate>() * 4;
    let pg = j.page(&[], 10, &Position::After(all[2].cursor()));
    assert_eq!(paged(&pg), (strs(&["m3", "m4", "m5", "m6"]), true, true));
    assert_eq!(
        texts(&j.errors),
        ["limit of held entries reached; newer entries left out"]
    );
    let mut j = one(t.path());
    j.held_limit = std::mem::size_of::<Candidate>() * 4;
    let pg = j.page(&[], 3, &Position::After(all[2].cursor()));
    assert_eq!(paged(&pg), (strs(&["m3", "m4", "m5"]), true, true));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A forward page reads only what its seek and its entries need: with
/// one seqnum id the bisect lands on the cursor's own entry (m3, not
/// shown), and an unreadable entry the bisect never tests (m0's chain
/// neighbour m1, chain index 0) isn't read, so not reported. A page back
/// goes past it, reported.
#[test]
fn a_forward_page_reads_only_what_its_seek_needs() {
    each_format(a_forward_page_reads_only_what_its_seek_needs_in);
}

fn a_forward_page_reads_only_what_its_seek_needs_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    c.set(l.entries[1] + O_SIZE, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&u_is_x(), 3, None);
    let mut j = one(t.path());
    let pg = j.page(&u_is_x(), 10, &Position::After(all[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m4", "m5"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
    let pg = j.page(&u_is_x(), 10, &Position::Before(all[0].cursor()));
    assert_eq!(messages(&pg.records), ["m0", "m2"]);
    assert_eq!(j.errors.shown.len(), 1, "{:?}", texts(&j.errors));
}

/// A value list whose in-line entry can't be read: systemd's bisect
/// returns that error (`generic_array_bisect_for_data` tests it first)
/// and journalctl leaves the file out. sb reports it, and the group
/// finds nothing in the file.
#[test]
fn an_unreadable_in_line_entry_is_reported_going_forward() {
    each_format(an_unreadable_in_line_entry_is_reported_going_forward_in);
}

fn an_unreadable_in_line_entry_is_reported_going_forward_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    c.set(l.entries[0] + O_SIZE, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&u_is_x(), 3, None);
    let mut j = one(t.path());
    let pg = j.page(&u_is_x(), 10, &Position::After(all[0].cursor()));
    assert!(pg.records.is_empty());
    assert!(!j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A cursor of another seqnum id and boot is placed by realtime, by
/// systemd 259's bisect (decision 10). Realtimes 10, 50, 20, 30, 45 and a
/// cursor at 40: the bisect tests 45 (right of the needle), 20 (left), 30
/// (left) and lands on 45 (journal-file.c `generic_array_bisect`), so
/// only m4 is shown, though m1 (50) is after the cursor by realtime: an
/// entry before the landing isn't shown going forward, and a page back
/// shows it (`more_older`).
#[test]
fn a_forward_page_ordered_by_realtime_starts_at_the_landing() {
    each_format(a_forward_page_ordered_by_realtime_starts_at_the_landing_in);
}

fn a_forward_page_ordered_by_realtime_starts_at_the_landing_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 5);
    // Seqnums 1 to 5, boot 7.
    for (&e, real) in l.entries.iter().zip([10u64, 50, 20, 30, 45]) {
        c.set(e + 24, real);
    }
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let elsewhere = Cursor {
        seqnum_id: [9; 16],
        seqnum: 1,
        boot_id: [9; 16],
        monotonic: 1,
        realtime: 40,
        xor_hash: 0,
    };
    let pg = j.page(&[], 10, &Position::After(elsewhere));
    assert_eq!(paged(&pg), (strs(&["m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// The same boot and another seqnum id: by monotonic time, bisecting
/// the `_BOOT_ID=` object's list (`journal_file_move_to_entry_by_monotonic`).
/// The cursor's monotonic time is m1's (2), so the bisect lands on m1,
/// which isn't the cursor's entry (another seqnum id): it is shown.
/// Without a `_BOOT_ID=` object the seek falls back to realtime.
#[test]
fn a_forward_page_of_the_same_boot_bisects_by_monotonic_time() {
    each_format(a_forward_page_of_the_same_boot_bisects_by_monotonic_time_in);
}

fn a_forward_page_of_the_same_boot_bisects_by_monotonic_time_in(format: Format) {
    let boot = format!("_BOOT_ID={}", "07".repeat(16));
    let in_boot: &[&[u8]] = &[boot.as_bytes()];
    let with_a: &[&[u8]] = &[boot.as_bytes(), b"A=1"];
    let (mut c, _e) = crafted::journal_of_in(format, &[with_a, in_boot, with_a, in_boot, with_a]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    // Monotonic time 2 is m1's; the realtime (before every entry) would
    // land on m0, so m1 first shows the boot's list was bisected.
    let same_boot = Cursor {
        seqnum_id: [9; 16],
        seqnum: 1,
        boot_id: [7; 16],
        monotonic: 2,
        realtime: 1,
        xor_hash: 1,
    };
    let pg = j.page(&[], 10, &Position::After(same_boot));
    assert_eq!(paged(&pg), (strs(&["m1", "m2", "m3", "m4"]), true, false));
    // With a query: the boot's list lands on m1, which lacks `A=1`, so
    // the seek steps to `A=1`'s next entry (m2), which is in the boot's
    // list too.
    let q = vec![vec![vec![b"A=1".to_vec()]]];
    let pg = j.page(&q, 10, &Position::After(same_boot));
    assert_eq!(paged(&pg), (strs(&["m2", "m4"]), true, false));
    // No `_BOOT_ID=`: by realtime, which lands on m1, whose realtime is
    // the cursor's (found counts as at or after, going down).
    let (mut c, _l) = crafted::journal_in(format, 5);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let by_realtime = Cursor {
        realtime: 1_000_002,
        ..same_boot
    };
    let pg = j.page(&[], 10, &Position::After(by_realtime));
    assert_eq!(paged(&pg), (strs(&["m1", "m2", "m3", "m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// systemd 259's forward page lands where its realtime bisect lands, in
/// a file whose clock stepped back (decision 10). Realtimes 10, 50, 5,
/// 45 and a cursor at 40 of another seqnum id and boot: the bisect
/// tests 45 (right of the needle), 50 (right), 10 (left) and lands on
/// 50, which isn't the cursor's entry, so it is shown, then the file's
/// entries after it: 50, 5, 45 (journal-file.c `generic_array_bisect`,
/// journalctl-show.c's `sd_journal_test_cursor`).
#[test]
fn a_forward_page_lands_where_the_realtime_bisect_does() {
    each_format(a_forward_page_lands_where_the_realtime_bisect_does_in);
}

fn a_forward_page_lands_where_the_realtime_bisect_does_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 4);
    for (&e, real) in l.entries.iter().zip([10u64, 50, 5, 45]) {
        c.set(e + 24, real);
    }
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let elsewhere = Cursor {
        seqnum_id: [9; 16],
        seqnum: 1,
        boot_id: [9; 16],
        monotonic: 1,
        realtime: 40,
        xor_hash: 0,
    };
    let pg = j.page(&[], 10, &Position::After(elsewhere));
    assert_eq!(paged(&pg), (strs(&["m1", "m2", "m3"]), true, false));
    let real: Vec<u64> = pg.records.iter().map(|r| r.cursor().realtime).collect();
    assert_eq!(real, [50, 5, 45]);
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// Difference 18: journalctl 255.1 and later (24.04, 26.04) step past
/// their landing only when it is the cursor's own entry, and so does
/// sb; 249 (22.04) always steps past it. A cursor whose entry has
/// vanished (here: one whose XOR hash no entry has) lands on the next
/// entry, which is shown; so is the next match after a cursor whose
/// entry doesn't match the query.
#[test]
fn difference_18_nothing_after_a_vanished_cursor_is_dropped() {
    each_format(difference_18_nothing_after_a_vanished_cursor_is_dropped_in);
}

fn difference_18_nothing_after_a_vanished_cursor_is_dropped_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 5);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let mut vanished = all[2].cursor();
    vanished.xor_hash ^= 1;
    let pg = j.page(&[], 10, &Position::After(vanished));
    assert_eq!(paged(&pg), (strs(&["m2", "m3", "m4"]), true, false));
    // The cursor's own entry is stepped past.
    let pg = j.page(&[], 10, &Position::After(all[2].cursor()));
    assert_eq!(messages(&pg.records), ["m3", "m4"]);
    // A cursor whose entry doesn't match: the next match is shown.
    let with_a: &[&[u8]] = &[b"A=1"];
    let (mut c, _e) = crafted::journal_of_in(format, &[with_a, &[], with_a, &[], with_a]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let unfiltered = j.tail(&[], 10, None);
    let q = vec![vec![vec![b"A=1".to_vec()]]];
    let pg = j.page(&q, 10, &Position::After(unfiltered[1].cursor()));
    assert_eq!(paged(&pg), (strs(&["m2", "m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A file the first step finds nothing in seeks again from the entry
/// the first step took (`next_beyond_location` keeps no direction after
/// an empty seek). Two files of one seqnum id, the second's clock behind
/// (as a 249 rotation can leave it), and a cursor of another seqnum id
/// and boot at realtime 150: the first file lands on its 200, the
/// second's realtimes (50, 60) are all before the cursor, so it finds
/// nothing; seeking again from the 200 entry, by seqnum, it lands on its
/// first entry, and the page goes on by seqnum.
#[test]
fn a_file_with_no_landing_seeks_again_from_the_first_entry() {
    each_format(a_file_with_no_landing_seeks_again_from_the_first_entry_in);
}

fn a_file_with_no_landing_seeks_again_from_the_first_entry_in(format: Format) {
    let file = |seqnums: [u64; 2], reals: [u64; 2]| {
        let (mut c, l) = crafted::journal_in(format, 2);
        c.b[72..88].fill(0x5a); // the header's seqnum id
        for ((&e, seq), real) in l.entries.iter().zip(seqnums).zip(reals) {
            c.set(e + 16, seq);
            c.set(e + 24, real);
        }
        c.write()
    };
    let (a, _f) = file([1, 2], [100, 200]);
    let (b, _g) = file([3, 4], [50, 60]);
    let mut j = Opened::new(&[a.path().to_path_buf(), b.path().to_path_buf()]);
    let elsewhere = Cursor {
        seqnum_id: [9; 16],
        seqnum: 1,
        boot_id: [9; 16],
        monotonic: 1,
        realtime: 150,
        xor_hash: 0,
    };
    let pg = j.page(&[], 10, &Position::After(elsewhere));
    let got: Vec<(usize, u64)> = pg
        .records
        .iter()
        .map(|r| (usize::from(r.cursor().realtime > 99), r.cursor().seqnum))
        .collect();
    assert_eq!(got, [(1, 2), (0, 3), (0, 4)]);
    assert!(pg.more_older && !pg.more_newer);
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A group's landing: the highest of its terms' landings, then the next
/// entry in every term (`next_for_match`). `B=1` is on m1, m2 and m4,
/// `C=1` on m0, m3 and m4; at m1's cursor B lands on m1 (a match at
/// the cursor counts) and C on m3, and the first entry with both is m4.
#[test]
fn a_groups_landing_is_the_next_entry_in_every_term() {
    each_format(a_groups_landing_is_the_next_entry_in_every_term_in);
}

fn a_groups_landing_is_the_next_entry_in_every_term_in(format: Format) {
    let with_b: &[&[u8]] = &[b"B=1"];
    let with_c: &[&[u8]] = &[b"C=1"];
    let both: &[&[u8]] = &[b"B=1", b"C=1"];
    let (mut c, _e) = crafted::journal_of_in(format, &[with_c, with_b, with_b, with_c, both]);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let q = vec![vec![vec![b"B=1".to_vec()], vec![b"C=1".to_vec()]]];
    let pg = j.page(&q, 10, &Position::After(all[1].cursor()));
    assert_eq!(paged(&pg), (strs(&["m4"]), false, false));
    // Two groups: the lower landing of the two.
    let q = vec![vec![vec![b"B=1".to_vec()]], vec![vec![b"C=1".to_vec()]]];
    let pg = j.page(&q, 10, &Position::After(all[1].cursor()));
    assert_eq!(paged(&pg), (strs(&["m2", "m3", "m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// One crafted entry's payloads.
type Row = &'static [&'static [u8]];

/// `c` written in place at `path` with its header counting `n`.
fn counted(c: &Crafted, path: &Path, n: u64) {
    let mut c = c.clone();
    c.set(H_N_ENTRIES, n);
    c.set(H_ARENA_SIZE, c.b.len() as u64 - 272);
    std::fs::write(path, &c.b).expect("write");
}

/// The DATA object of `payload` in `c`, found by its bytes.
fn data_of(c: &Crafted, payload: &[u8]) -> u64 {
    let at = c.b.windows(payload.len()).position(|w| w == payload);
    at.expect("the payload") as u64 - c.format().payload_at()
}

/// A forward page over a file written during it (decision 13), from a
/// cursor at m1 (seqnum 2): `A=1` on m0 and m2, `C=1` on m1, `B=1` on
/// m3 when `b` is set. The header counts m0 to m2 at the page's first
/// read, and m2 isn't in `A=1`'s list yet (the mirror case); `B=1`'s
/// list holds m3, which the seam's header read counts.
fn forward_over_a_written_file(format: Format, with_b: bool) -> Vec<String> {
    let (in_a, in_c, in_b): (Row, Row, Row) = (&[b"A=1"], &[b"C=1"], &[b"B=1"]);
    let mut rows = vec![in_a, in_c, in_a];
    if with_b {
        rows.push(in_b);
    }
    let (whole, _e) = crafted::journal_of_in(format, &rows);
    let mut early = whole.clone();
    early.set(data_of(&early, b"A=1") + D_N_ENTRIES, 1);
    let t = tempfile::NamedTempFile::new().expect("temp file");
    counted(&early, t.path(), 3);
    let all = rows.len() as u64;
    let mut j = one(t.path());
    let mut groups = vec![vec![vec![b"A=1".to_vec()]]];
    if with_b {
        groups.push(vec![vec![b"B=1".to_vec()]]);
    }
    let at = Position::After(cursor(0, 2, 7, 2, 1_000_002));
    let pg = crate::testing::seam::between_header_reads(
        move |p| counted(&whole, p, all),
        || j.page(&groups, 10, &at),
    );
    messages(&pg.records)
}

/// A forward page takes an entry its second header read added by the
/// cursor's order, also when it lies before the landing the seek found:
/// `A=1`'s list has nothing after the cursor, `B=1`'s lands on m3, and
/// m2, re-read and matching `A=1`, is after the cursor, so it is shown
/// first.
#[test]
fn a_forward_page_takes_a_reread_entry_before_its_landing() {
    each_format(|format| {
        assert_eq!(forward_over_a_written_file(format, true), ["m2", "m3"]);
    });
}

/// The landing itself can be an entry the second header read added:
/// no list has anything after the cursor, and the re-read m2 is after
/// it.
#[test]
fn a_forward_pages_landing_can_be_a_reread_entry() {
    each_format(|format| {
        assert_eq!(forward_over_a_written_file(format, false), ["m2"]);
    });
}

/// A file broken between a filtered page's two header reads (its
/// signature overwritten in place, or cut short) keeps the first
/// read's count: its entries are read as that header gave them (gone
/// when cut short), and the second read's failure is reported with the
/// file's path.
#[test]
fn a_file_broken_between_header_reads_keeps_the_first_reads_count() {
    fn overwritten(p: &Path) {
        let mut b = std::fs::read(p).expect("read");
        b[0] = b'X';
        std::fs::write(p, b).expect("write");
    }
    fn cut(p: &Path) {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(p)
            .expect("open");
        f.set_len(100).expect("cut");
    }
    // Overwritten, the entries are still there to read; cut short,
    // they are gone.
    // How the file is broken, the error, and the entries shown.
    type Case = (fn(&Path), &'static str, &'static [&'static str]);
    let cases: [Case; 2] = [
        (overwritten, ": not a journal file", &["m0", "m2"]),
        (cut, "read the header", &[]),
    ];
    each_format(|format| {
        let (in_a, in_c): (Row, Row) = (&[b"A=1"], &[b"C=1"]);
        let (whole, _e) = crafted::journal_of_in(format, &[in_a, in_c, in_a]);
        for (break_it, why, shown) in cases {
            let t = tempfile::NamedTempFile::new().expect("temp file");
            counted(&whole, t.path(), 3);
            let mut j = one(t.path());
            let groups = vec![vec![vec![b"A=1".to_vec()]]];
            let reads = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = std::rc::Rc::clone(&reads);
            let pg = crate::testing::seam::between_header_reads(
                move |p| {
                    seen.set(seen.get() + 1);
                    break_it(p);
                },
                || j.page(&groups, 10, &Position::Tail),
            );
            assert_eq!(reads.get(), 1, "{why}");
            assert_eq!(messages(&pg.records), shown, "{why}");
            // The count handed over is the first read's, not one the
            // broken header gave.
            assert_eq!(pg.counts, [3], "{why}");
            assert!(
                j.errors
                    .shown
                    .iter()
                    .any(|e| e.to_string().contains(why) && e.path() == Some(t.path())),
                "{why}: {:?}",
                texts(&j.errors)
            );
        }
    });
}

/// A zero slot in a value's list (a crash before journald wrote it)
/// doesn't hide the list's other entries going forward: the walk's
/// start is found around it, and the zero is skipped (Difference 8).
/// `U=x`'s chain is m1 to m5; m5's slot is zeroed. m5 isn't shown: the
/// page's second header read (decision 13) finds it carrying `U=x` but
/// not in the list, as journalctl's view doesn't hold it either.
#[test]
fn a_zero_slot_hides_nothing_going_forward() {
    each_format(a_zero_slot_hides_nothing_going_forward_in);
}

fn a_zero_slot_hides_nothing_going_forward_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    let shared_array = c.get(l.shared + D_ENTRY_ARRAY);
    c.set_array_item(shared_array, 4, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let pg = j.page(&u_is_x(), 10, &Position::After(all[2].cursor()));
    assert_eq!(paged(&pg), (strs(&["m3", "m4"]), true, false));
    let pg = j.page(&u_is_x(), 1, &Position::After(all[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m1"]), true, true));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A zero slot in the middle of a value's list: the bisect for the
/// walk's start is cut short there and finds nothing, so the list is
/// read from its head, and the entries after the zero are shown. `U=x`'s
/// chain is m1, m2, 0, m4, m5 (m3's slot zeroed).
#[test]
fn a_zero_slot_mid_list_hides_nothing_going_forward() {
    each_format(a_zero_slot_mid_list_hides_nothing_going_forward_in);
}

fn a_zero_slot_mid_list_hides_nothing_going_forward_in(format: Format) {
    let (mut c, l) = crafted::journal_in(format, 6);
    let shared_array = c.get(l.shared + D_ENTRY_ARRAY);
    c.set_array_item(shared_array, 2, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let pg = j.page(&u_is_x(), 10, &Position::After(all[2].cursor()));
    assert_eq!(paged(&pg), (strs(&["m4", "m5"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
    // An array whose first slot is zero can't be landed in: systemd's
    // bisect takes the array's first item when it finds an entry
    // (`found:` in `generic_array_bisect`) and fails with -EBADMSG on a
    // 0, so journalctl leaves the file out. sb reports it.
    let (mut c, l) = crafted::journal_in(format, 6);
    c.set_array_item(l.main_array, 0, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let pg = j.page(&[], 10, &Position::After(all[2].cursor()));
    assert!(pg.records.is_empty());
    assert!(
        texts(&j.errors).iter().any(|e| e.ends_with("lists 0")),
        "{:?}",
        texts(&j.errors)
    );
}

/// The walk's start can't fail on a zero either: with `U=x`'s chain
/// [0, m2, m3, m4] (m1's slot zeroed) and the landing from `B=1` (m2),
/// the walk's bisect for `U=x` lands in the array whose first item is
/// the zero, which systemd's `found:` refuses; the walk reads the list
/// from its head instead, and m3 and m4 are shown.
#[test]
fn a_zero_first_slot_hides_nothing_from_the_walk() {
    each_format(a_zero_first_slot_hides_nothing_from_the_walk_in);
}

fn a_zero_first_slot_hides_nothing_from_the_walk_in(format: Format) {
    let with_u: &[&[u8]] = &[b"U=x"];
    let both: &[&[u8]] = &[b"U=x", b"B=1"];
    let (mut c, entries) = crafted::journal_of_in(format, &[with_u, with_u, both, with_u, with_u]);
    let shared =
        c.b.windows(3).position(|w| w == b"U=x").expect("U=x") as u64 - format.payload_at();
    let chain = c.get(shared + D_ENTRY_ARRAY);
    assert_eq!(c.array_item(chain, 0), entries[1]);
    c.set_array_item(chain, 0, 0);
    let (t, _f) = c.write();
    let mut j = one(t.path());
    let all = j.tail(&[], 10, None);
    let q = vec![vec![vec![b"U=x".to_vec()]], vec![vec![b"B=1".to_vec()]]];
    let pg = j.page(&q, 10, &Position::After(all[1].cursor()));
    assert_eq!(paged(&pg), (strs(&["m2", "m3", "m4"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// A flushed copy in a second file is shown once going forward too,
/// from the earlier file.
#[test]
fn a_forward_page_shows_a_flushed_copy_once() {
    each_format(a_forward_page_shows_a_flushed_copy_once_in);
}

fn a_forward_page_shows_a_flushed_copy_once_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 4);
    let (run, _f) = c.write();
    let (var, _g) = c.write();
    let mut j = Opened::new(&[run.path().to_path_buf(), var.path().to_path_buf()]);
    let all = j.tail(&u_is_x(), 10, None);
    assert_eq!(messages(&all), ["m0", "m1", "m2", "m3"]);
    let pg = j.page(&u_is_x(), 10, &Position::After(all[0].cursor()));
    assert_eq!(paged(&pg), (strs(&["m1", "m2", "m3"]), true, false));
    assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
}

/// `H_STATE`, and its `STATE_ARCHIVED` and `STATE_ONLINE` (journal-def.h).
const STATE: usize = 16;
const ARCHIVED: u8 = 2;
const ONLINE: u8 = 1;
/// `tail_entry_offset`.
const H_TAIL_ENTRY: u64 = 264;

/// A journal of 60 entries whose main list is a chain of arrays, as
/// journald grows it, with the entries' offsets.
fn chained(format: Format) -> (Crafted, Vec<u64>) {
    let (mut c, l) = journal_in(format, 60);
    let mut rest = &l.entries[..];
    let mut link = H_ENTRY_ARRAY_OFFSET;
    for n in [4, 8, 16, 32] {
        let (items, after) = rest.split_at(n);
        let array = c.array(items, n, 0);
        c.set(link, array);
        (link, rest) = (array + A_NEXT, after);
    }
    // Last in the arena, so a smaller header cuts no array off.
    c.data(b"LAST=1");
    (c, l.entries)
}

/// The newest entry `lasts` gives of the file at `path`: its offset and
/// sequence number, the errors' texts and the preads it took.
fn last_at(path: &Path) -> (Option<(u64, u64)>, Vec<String>, u64) {
    let opener = Opener::default();
    let (files, failed) = open(&[path.to_path_buf()], &opener, crate::OUTPUT_DEFAULT);
    assert!(failed.is_empty());
    let before = opener.counts().preads;
    let mut errors = ReadErrors::default();
    let last = lasts(&files, &mut errors).remove(0);
    let preads = opener.counts().preads - before;
    (last.map(|(o, e)| (o, e.seqnum)), texts(&errors), preads)
}

/// An archived file's newest entry is read where its header says, in one
/// pread, where the same file with no such field (journald before 254)
/// walks its main list's arrays; a tail page is the same either way.
#[test]
fn an_archived_files_newest_entry_is_where_its_header_says() {
    each_format(|format| {
        let (mut c, entries) = chained(format);
        c.b[STATE] = ARCHIVED;
        c.set(H_TAIL_ENTRY, entries[59]);
        let named = c.file();
        c.set(88, 264); // header_size
        let older = c.file();
        let want = Some((entries[59], 60));
        assert_eq!(last_at(named.path()), (want, vec![], 1), "{format:?}");
        let (last, errors, preads) = last_at(older.path());
        assert_eq!((last, errors), (want, vec![]), "{format:?}");
        assert!(preads > 4, "{format:?}: {preads} preads");
        let page = |path: &Path| {
            let mut j = one(path);
            let records: Vec<_> = j
                .tail(&[], 10, None)
                .iter()
                .map(|r| (r.cursor(), r.message().map(<[u8]>::to_vec)))
                .collect();
            assert!(j.errors.is_empty(), "{:?}", texts(&j.errors));
            assert_eq!(records.len(), 10);
            let end = end_of(&j.files, &mut j.errors);
            (records, end.newest)
        };
        assert_eq!(page(named.path()), page(older.path()), "{format:?}");
    });
}

/// journald counts an entry before it names it in the header
/// (`journal_file_link_entry`), so a file it was writing, live or left as
/// `.journal~` by one that died there, can name the entry before its
/// newest: both are walked.
#[test]
fn a_file_not_archived_is_walked_for_its_newest_entry() {
    let (mut c, entries) = chained(Format::Compact);
    c.b[STATE] = ONLINE;
    c.set(H_TAIL_ENTRY, entries[58]);
    let dir = tempfile::tempdir().expect("dir");
    for name in ["system.journal", "system@1.journal~"] {
        let path = dir.path().join(name);
        std::fs::copy(c.file().path(), &path).expect("copy");
        let (last, errors, _preads) = last_at(&path);
        assert_eq!((last, errors), (Some((entries[59], 60)), vec![]), "{name}");
    }
}

/// An archived file whose header names no entry, or something that can't
/// be read as one, is walked as before, with no error of its own.
#[test]
fn an_archived_file_whose_header_names_no_entry_is_walked() {
    let (mut c, entries) = chained(Format::Regular);
    c.b[STATE] = ARCHIVED;
    let array = c.get(H_ENTRY_ARRAY_OFFSET);
    for offset in [0, array, entries[59] + 4, 1 << 40, u64::MAX - 7] {
        c.set(H_TAIL_ENTRY, offset);
        let (last, errors, _preads) = last_at(c.file().path());
        assert_eq!(
            (last, errors),
            (Some((entries[59], 60)), vec![]),
            "{offset:#x}"
        );
    }
    // A file with no entry has no newest one, whatever its header names.
    c.set(H_TAIL_ENTRY, entries[59]);
    c.set(H_N_ENTRIES, 0);
    assert_eq!(last_at(c.file().path()), (None, vec![], 0));
}

/// A page's end: each file's inode and count, and the newest entry
/// across them, unfiltered, the earlier file's on a tie, with its
/// directory; a file with no entries adds no newest entry; one whose
/// newest can't be read adds its error and gives the next readable one.
#[test]
fn the_end_names_the_files_and_the_newest_entry() {
    each_format(the_end_names_the_files_and_the_newest_entry_in);
}

fn the_end_names_the_files_and_the_newest_entry_in(format: Format) {
    // Two copies of one journal in two directories, as a flush leaves
    // /run's entries in /var: the tie goes to the earlier file's.
    let (mut c, _l) = crafted::journal_in(format, 3);
    let (run, var) = (
        tempfile::tempdir().expect("dir"),
        tempfile::tempdir().expect("dir"),
    );
    let first = run.path().join("system.journal");
    let second = var.path().join("system.journal");
    std::fs::copy(c.file().path(), &first).expect("write");
    std::fs::copy(c.file().path(), &second).expect("write");
    let (empty, _h) = Crafted::new_in(format).write();
    let j = Opened::new(&[empty.path().to_path_buf(), first.clone(), second.clone()]);
    let mut errors = ReadErrors::default();
    let e = end_of(&j.files, &mut errors);
    assert!(errors.is_empty(), "{:?}", texts(&errors));
    let counts: Vec<u64> = e.files.iter().map(|f| f.n_entries).collect();
    assert_eq!(counts, [0, 3, 3]);
    assert_eq!(e.files[1].inode, j.files[1].inode);
    let (newest, dir) = e.newest.expect("an entry");
    assert_eq!(newest.seqnum, 3);
    assert_eq!(dir.as_deref(), Some(run.path()));
    let swapped = Opened::new(&[second.clone(), first.clone()]);
    let e2 = end_of(&swapped.files, &mut errors);
    assert_eq!(e2.newest.expect("an entry").1.as_deref(), Some(var.path()));
    // The newer of two files, whichever is first; seqnum 3 against 4.
    let (mut c, l) = crafted::journal_in(format, 4);
    c.set(l.entries[3] + 16, 4);
    let (newer, _n) = c.write();
    let j = Opened::new(&[first.clone(), newer.path().to_path_buf()]);
    let e = end_of(&j.files, &mut errors);
    assert_eq!(e.newest.expect("an entry").0.seqnum, 4);
    // An unreadable newest entry: reported, and the next readable one
    // is the newest, as systemd's `generic_array_get` going up skips a
    // bad entry (v259 journal-file.c); none readable, no entry.
    let (mut c, l) = crafted::journal_in(format, 2);
    c.set(l.entries[1] + O_SIZE, 0);
    let (bad, _b) = c.clone().write();
    let j = Opened::new(&[bad.path().to_path_buf()]);
    let e = end_of(&j.files, &mut errors);
    assert_eq!(e.files.len(), 1);
    assert_eq!(e.newest.map(|(c, _)| c.seqnum), Some(1));
    assert_eq!(errors.shown.len(), 1, "{:?}", texts(&errors));
    c.set(l.entries[0] + O_SIZE, 0);
    let (none, _n) = c.write();
    let j = Opened::new(&[none.path().to_path_buf()]);
    let mut errors = ReadErrors::default();
    let e = end_of(&j.files, &mut errors);
    assert_eq!((e.files.len(), e.newest), (1, None));
    assert_eq!(errors.shown.len(), 2, "{:?}", texts(&errors));
}

/// The position a page is read at goes through to the walk.
#[test]
fn a_page_reads_at_its_position() {
    each_format(a_page_reads_at_its_position_in);
}

fn a_page_reads_at_its_position_in(format: Format) {
    let (mut c, _l) = crafted::journal_in(format, 5);
    let (t, _f) = c.write();
    let journal = crate::Journal::open(
        crate::Source::Files(vec![t.path().to_path_buf()]),
        &crate::Release::parse("26.04").expect("a release"),
    )
    .expect("opens");
    let q = crate::Query::field(&crate::FieldName::new(b"U").expect("name"), b"x");
    let limits = crate::Limits::default();
    let tail = journal.page(&q, &Position::Tail, 2, &limits);
    assert_eq!(messages(&tail.records), ["m3", "m4"]);
    let back = journal.page(&q, &Position::Before(tail.records[0].cursor()), 2, &limits);
    assert_eq!(messages(&back.records), ["m1", "m2"]);
    assert!(tail.errors.is_empty() && back.errors.is_empty());
}

/// `cap_candidate_items` charges both `Candidate` struct bytes and
/// pre-parsed item heap bytes against one `held_bytes` ceiling, dropping
/// `items` once the combined total would exceed it.
#[test]
fn cap_candidate_items_bounds_held_item_bytes() {
    let mut a = rec(1, 1, 9, 10, 100);
    a.items = Some(vec![100, 200].into_boxed_slice()); // 16 bytes
    let mut b = rec(1, 2, 9, 20, 200);
    b.items = Some(vec![300, 400].into_boxed_slice()); // 16 bytes
    let struct_size = std::mem::size_of::<Candidate>();
    // Room for two structs plus one 16-byte item array, not two.
    let budget = 2 * struct_size + 24;
    let mut used = 0;
    cap_candidate_items(&mut a, &mut used, budget);
    cap_candidate_items(&mut b, &mut used, budget);
    assert!(a.items.is_some());
    assert!(b.items.is_none());
    assert_eq!(used, 2 * struct_size + 16);
}

/// A multi-file scan compacts exhausted file walks out of `Merge` while
/// continuing to drain the remaining files in order across steps.
#[test]
fn scan_back_compacts_exhausted_walks_across_multiple_files() {
    let (mut short, s) = crafted::journal(3);
    for (i, &e) in s.entries.iter().enumerate() {
        short.set(e + 24, 10_000 + i as u64); // newer realtimes than `long`
        short.set(e + 32, 1_000 + i as u64);
    }
    let (mut long, l) = crafted::journal(10);
    long.b[72..88].copy_from_slice(&[2; 16]); // distinct seqnum id
    for (i, &e) in l.entries.iter().enumerate() {
        long.set(e + 24, 1_000 + i as u64); // older realtimes than `short`
        long.set(e + 32, 10 + i as u64);
    }
    let (short_t, long_t) = (short.file(), long.file());
    let opener = Opener::default();
    let (files, failed) = open(
        &[short_t.path().to_path_buf(), long_t.path().to_path_buf()],
        &opener,
        crate::OUTPUT_DEFAULT,
    );
    assert!(failed.is_empty());
    let q = u_is_x();
    let mut seen = Vec::new();
    let bounds = Bounds {
        payload: crate::OUTPUT_DEFAULT,
        held: crate::OUTPUT_DEFAULT,
    };
    let _ = scan_back(
        &files,
        &q,
        &Position::Tail,
        2,
        bounds,
        &BootOrder::none(),
        &mut |records, errors| {
            assert!(errors.is_empty());
            seen.extend(
                records
                    .into_iter()
                    .map(|r| String::from_utf8_lossy(r.message().expect("message")).into_owned()),
            );
            ControlFlow::Continue(())
        },
    );
    assert_eq!(seen.len(), 13);
    // First 3 from `short` (newest), then all 10 from `long` after `short` is compacted out.
    assert_eq!(&seen[..3], ["m2", "m1", "m0"]);
    assert_eq!(seen[3], "m9");
    assert_eq!(seen[12], "m0");
}

/// The remembered objects never pass their bound; the newest is kept.
#[test]
fn others_are_emptied_when_full() {
    let mut others = Others::default();
    for i in 0..OTHERS as u64 {
        others.add((0, i));
    }
    assert_eq!(others.0.len(), OTHERS);
    others.add((1, 0));
    assert_eq!(others.0.len(), 1);
    assert!(others.0.contains(&(1, 0)));
}
