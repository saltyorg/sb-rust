//! The order between boots that systemd 255 and later put into
//! sd-journal's order between entries (src/libsystemd/sd-journal/
//! sd-journal.c, v255 and v259 alike): `compare_boot_ids`, called by
//! `compare_locations` (the merge's heads) and `compare_with_location`
//! (a head against the entry just taken, or the cursor) between the
//! monotonic and the realtime step, when the two boot ids differ.
//!
//! systemd's table, `newest_by_boot_id`, holds per boot id a priority
//! queue of the open files whose tail entry (`journal_file_read_tail_timestamp`,
//! read for every file sd-journal adds, matching or not) is of that boot,
//! the highest tail monotonic time first
//! (`journal_file_newest_monotonic_compare`). `compare_boot_ids` takes
//! each boot's first file (`journal_file_find_newest_for_boot_id`) and
//! orders the boots by those files' tail realtime, but only when both
//! files' machine ids (`newest_machine_id`) are equal: the header's in 255
//! to 259.8, the tail entry's `_MACHINE_ID=` where it has one in 259.9
//! (`BootRule::NewestTailEntryMachine`, `name_machines`); a boot not in
//! the table, or two machines, compare equal, and the realtime step
//! decides, as in 249.
//! On equal tail monotonic times the file added first stays first: the
//! queue's `shuffle_up` (src/basic/prioq.c, v255 and v259) moves an item up
//! only past a parent that compares greater, and nothing is re-shuffled
//! for files that don't change (the tail is read again only when the
//! file's mtime, or in v259 its tail offset, changed). sb adds files in
//! its own file order, as for the merges' tie rule, where journalctl adds
//! a directory's files in readdir order. That matters only on a tie of
//! tail monotonic times within one boot, in practice two copies of one
//! entry (a flush), whose realtimes and machine are the same too.
//!
//! systemd 249 has no table (`journal_file_compare_locations`, v249
//! journal-file.c): `BootOrder::none`, which compares every pair of boots
//! equal.

use crate::file::Tail;
use foldhash::fast::RandomState;
use std::cmp::Ordering;
use std::collections::HashMap;

/// Each boot's newest file's tail, for ordering entries of different
/// boots. Built once per page from the files it opened.
#[derive(Debug)]
pub(crate) struct BootOrder {
    /// Per boot, its newest file's tail and that file's index in the
    /// table's input. Hashed with foldhash's `RandomState`
    /// (<https://docs.rs/foldhash/0.2.0/foldhash/fast/struct.RandomState.html>).
    newest: HashMap<[u8; 16], (usize, Tail), RandomState>,
    /// The release has the boot step (255 and later), even when the
    /// table is empty.
    active: bool,
}

impl BootOrder {
    /// No boot step: systemd 249's order.
    pub(crate) fn none() -> Self {
        Self {
            newest: HashMap::with_hasher(RandomState::default()),
            active: false,
        }
    }

    /// Whether the release orders boots by the table (`of`), not
    /// `none`.
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    /// The table of the files' tails, in file order (`None` for a file
    /// with no tail: not in the table). Per boot, the tail with the
    /// highest monotonic time, the first on a tie.
    pub(crate) fn of(tails: impl IntoIterator<Item = Option<Tail>>) -> Self {
        let mut newest: HashMap<[u8; 16], (usize, Tail), RandomState> =
            HashMap::with_hasher(RandomState::default());
        for (i, tail) in tails.into_iter().enumerate() {
            let Some(t) = tail else { continue };
            newest
                .entry(t.boot_id)
                .and_modify(|cur| {
                    // Strictly greater keeps the first file on a tie.
                    if t.monotonic > cur.1.monotonic {
                        *cur = (i, t);
                    }
                })
                .or_insert((i, t));
        }
        Self {
            newest,
            active: true,
        }
    }

    /// 259.9's machine ids (v259-stable commit 2d8b0b6a0aaf): each boot's
    /// newest file's id becomes the one `machine` names for that file (by
    /// its index in `of`'s input; `None` keeps the header's). Only those
    /// files are asked, since the queue picks the newest by monotonic time
    /// alone (`journal_file_newest_monotonic_compare`) and
    /// `compare_boot_ids` compares only theirs; and none at all with fewer
    /// than two boots in the table, where no two machine ids are compared.
    /// The same order as reading every file's, for fewer reads.
    pub(crate) fn name_machines(&mut self, mut machine: impl FnMut(usize) -> Option<[u8; 16]>) {
        if self.newest.len() < 2 {
            return;
        }
        for (i, t) in self.newest.values_mut() {
            if let Some(id) = machine(*i) {
                t.machine_id = id;
            }
        }
    }

    /// `compare_boot_ids(a, b)`: by the boots' newest tails' realtime,
    /// when both are in the table and of one machine; else equal.
    pub(crate) fn compare(&self, a: &[u8; 16], b: &[u8; 16]) -> Ordering {
        if self.newest.len() < 2 {
            return Ordering::Equal;
        }
        match (self.newest.get(a), self.newest.get(b)) {
            (Some((_, x)), Some((_, y))) if x.machine_id == y.machine_id => {
                x.realtime.cmp(&y.realtime)
            }
            _ => Ordering::Equal,
        }
    }
}

#[cfg(test)]
mod tests;
