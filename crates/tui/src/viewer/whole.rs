//! The whole-log search's matches (tui spec, "Whole-log search, save and
//! print"): every match the search knows, in log order, loaded or not,
//! as three parts: the older side's, those in the buffer when the search
//! started (and the follow's since), and the newer side's.
//!
//! - **Order:** the older part runs oldest to nearest, the newer part
//!   nearest to newest, so the parts joined are log order whichever order
//!   each side's matches come in (`Order`): a side that sends nearest
//!   first grows outward, one that sends farthest first grows inward.
//! - **The cap** (tui spec, "Matches kept"): at most `cap` a side. A side
//!   that sends nearest first stops itself there; for one that sends
//!   farthest first the farthest are dropped, so the nearest are kept.
//! - **Known:** a side that sends farthest first doesn't know its nearest
//!   match until it ends, so a jump into it waits for its end (`known`).
//! - **The follow's matches** join the middle. Only the middle's matches
//!   move between the buffer and a side: when the buffer drops a line of
//!   the middle's, the match counts toward that side (`before`, `after`:
//!   the middle's ends outside the buffer), and the side's cap holds: its
//!   farthest match goes. The older and newer parts stay counted as their
//!   sides, whatever the buffer holds. Each is O(1) a line: a middle match
//!   is found by its serial (`Part::Middle`), not by a walk.
//! - **Positions** are the source's, compared by equality: a journal
//!   cursor has no order of its own outside sb-journal.

use std::cell::Cell;
use std::collections::hash_map::Entry as Slot;
use std::collections::{HashMap, VecDeque};

use jiff::Timestamp;

use crate::source::{Found, Order, Position, SearchEnd, Side};

/// A match the search knows: its entry's position and how many matches
/// the entry holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) position: Position,
    pub(crate) count: usize,
}

/// How one side of the search stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SideState {
    /// The side reads (it was asked for and hasn't ended).
    pub(crate) running: bool,
    /// The order its matches come in, once one step has come.
    pub(crate) order: Option<Order>,
    pub(crate) end: Option<SearchEnd>,
}

impl SideState {
    fn asked(asked: bool) -> Self {
        Self {
            running: asked,
            order: None,
            end: None,
        }
    }

    /// Whether the part's match nearest the buffer is known: always for a
    /// side that sends nearest first, else once it has ended.
    fn nearest_known(&self) -> bool {
        !self.running || self.order == Some(Order::NearestFirst)
    }
}

/// Which part a match is in, paired with its signed serial, which gives
/// its O(1) index from the part's first element (`older_base`,
/// `middle_base`, or `newer_base`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Older(i64),
    Middle(i64),
    Newer(i64),
}

/// The matches of one whole-log search.
#[derive(Debug)]
pub(crate) struct Whole {
    /// The viewer's count of its searches: a step of another is dropped.
    pub(crate) id: u64,
    /// When it started: the progress's ages are from here.
    pub(crate) started: Timestamp,
    older: VecDeque<Hit>,
    middle: VecDeque<Hit>,
    newer: VecDeque<Hit>,
    /// Every position held, so none is held twice, and its part + serial.
    known: HashMap<Position, Part>,
    /// Signed serial of each part's first match (decrements on `push_front`,
    /// increments on `pop_front`).
    older_base: i64,
    middle_base: i64,
    newer_base: i64,
    /// Cached `(i, count_before(i))` for O(1) redraws and ±1 `n`/`N` steps;
    /// cleared whenever a match is added or removed.
    count_cache: Cell<Option<(usize, usize)>>,
    /// The middle's first `before` and last `after` matches are outside
    /// the buffer, on its older and its newer side.
    before: usize,
    after: usize,
    /// The cap dropped a match at the newest end: the follow's matches
    /// can't join there without a gap. With `lost_oldest` (one dropped at
    /// the oldest end), the limit's indicator stays once shown.
    lost_newest: bool,
    lost_oldest: bool,
    /// The sum of the matches' counts.
    total: usize,
    cap: usize,
    pub(crate) older_side: SideState,
    pub(crate) newer_side: SideState,
    /// The time of the last entry a side read, for the progress.
    pub(crate) reached: Option<Timestamp>,
}

impl Whole {
    /// A search with `middle` (the buffer's matches, in log order) and
    /// the sides asked for.
    pub(crate) fn new(
        id: u64,
        started: Timestamp,
        middle: Vec<Hit>,
        older: bool,
        newer: bool,
        cap: usize,
    ) -> Self {
        let mut whole = Self {
            id,
            started,
            older: VecDeque::new(),
            middle: VecDeque::new(),
            newer: VecDeque::new(),
            known: HashMap::new(),
            older_base: 0,
            middle_base: 0,
            newer_base: 0,
            count_cache: Cell::new(None),
            before: 0,
            after: 0,
            lost_newest: false,
            lost_oldest: false,
            total: 0,
            cap,
            older_side: SideState::asked(older),
            newer_side: SideState::asked(newer),
            reached: None,
        };
        for hit in middle {
            whole.push_middle(hit);
        }
        whole
    }

    /// `hit` at the middle's newest end, unless it is held already.
    fn push_middle(&mut self, hit: Hit) {
        let serial = self.middle_base + i64::try_from(self.middle.len()).unwrap_or(i64::MAX);
        if self.hold(&hit, Part::Middle(serial)) {
            self.middle.push_back(hit);
        }
    }

    /// `hit` known in `part`, counted; `false` if it was held already.
    fn hold(&mut self, hit: &Hit, part: Part) -> bool {
        match self.known.entry(hit.position.clone()) {
            Slot::Occupied(_) => false,
            Slot::Vacant(vacant) => {
                vacant.insert(part);
                self.total += hit.count;
                self.count_cache.set(None);
                true
            }
        }
    }

    /// `hit` no longer held.
    fn forget(&mut self, hit: &Hit) {
        self.total -= hit.count;
        self.known.remove(&hit.position);
        self.count_cache.set(None);
    }

    /// A step of a side: its matches joined in log order, the cap kept,
    /// and its end.
    pub(crate) fn step(
        &mut self,
        side: Side,
        order: Order,
        found: Vec<Found>,
        reached: Option<Timestamp>,
        end: Option<SearchEnd>,
    ) {
        // The oldest reached, whichever side: the progress is how far
        // back the search has read (tui spec, "Progress").
        if let Some(reached) = reached {
            self.reached = Some(self.reached.map_or(reached, |old| old.min(reached)));
        }
        for f in found {
            let hit = Hit {
                position: f.position,
                count: f.count,
            };
            // Older nearest first and newer farthest first grow at the
            // older end of their part; the others at the newer end.
            let at_front = matches!(
                (side, order),
                (Side::Older, Order::NearestFirst) | (Side::Newer, Order::FarthestFirst)
            );
            let serial = match (side, at_front) {
                (Side::Older, true) => self.older_base - 1,
                (Side::Older, false) => {
                    self.older_base + i64::try_from(self.older.len()).unwrap_or(i64::MAX)
                }
                (Side::Newer, true) => self.newer_base - 1,
                (Side::Newer, false) => {
                    self.newer_base + i64::try_from(self.newer.len()).unwrap_or(i64::MAX)
                }
            };
            let held = match side {
                Side::Older => Part::Older(serial),
                Side::Newer => Part::Newer(serial),
            };
            if !self.hold(&hit, held) {
                continue;
            }
            let (part, base) = match side {
                Side::Older => (&mut self.older, &mut self.older_base),
                Side::Newer => (&mut self.newer, &mut self.newer_base),
            };
            if at_front {
                *base = serial;
                part.push_front(hit);
            } else {
                part.push_back(hit);
            }
            self.trim(side);
        }
        let state = match side {
            Side::Older => &mut self.older_side,
            Side::Newer => &mut self.newer_side,
        };
        state.order = Some(order);
        if let Some(end) = end {
            state.running = false;
            state.end = Some(end);
        }
    }

    /// A match the follow brought, at the newest end.
    pub(crate) fn followed(&mut self, hit: Hit) {
        if self.newer.is_empty() {
            self.push_middle(hit);
        } else {
            let serial = self.newer_base + i64::try_from(self.newer.len()).unwrap_or(i64::MAX);
            if self.hold(&hit, Part::Newer(serial)) {
                self.newer.push_back(hit);
            }
        }
    }

    /// The cap on `side`: past it, the side's farthest match goes (the
    /// older part's oldest, the newer part's newest), from the middle's
    /// end outside the buffer once the part is empty.
    fn trim(&mut self, side: Side) {
        loop {
            // Past the cap, the part is empty only while the middle has
            // matches outside the buffer on that side.
            let gone = match side {
                Side::Older if self.older.len() + self.before > self.cap => {
                    self.lost_oldest = true;
                    if let Some(hit) = self.older.pop_front() {
                        self.older_base += 1;
                        Some(hit)
                    } else {
                        self.before -= 1;
                        self.middle_base += 1;
                        self.middle.pop_front()
                    }
                }
                Side::Newer if self.newer.len() + self.after > self.cap => {
                    self.lost_newest = true;
                    self.newer.pop_back().or_else(|| {
                        self.after -= 1;
                        self.middle.pop_back()
                    })
                }
                _ => None,
            };
            let Some(gone) = gone else {
                return;
            };
            self.forget(&gone);
        }
    }

    /// The middle index of `position`, if a middle match.
    fn middle_index(&self, position: &Position) -> Option<usize> {
        match self.known.get(position) {
            Some(Part::Middle(serial)) => usize::try_from(serial - self.middle_base).ok(),
            _ => None,
        }
    }

    /// The buffer dropped the line at `position` from its older end
    /// (`front`) or its newer end: a middle match there, and every middle
    /// match beyond it, is outside the buffer on that side, and the side's
    /// cap holds.
    pub(crate) fn dropped(&mut self, position: &Position, front: bool) {
        let len = self.middle.len();
        if let Some(i) = self.middle_index(position) {
            if front {
                self.before = self.before.max(i + 1);
                self.after = self.after.min(len - self.before);
            } else {
                self.after = self.after.max(len - i);
                self.before = self.before.min(len - self.after);
            }
        }
        self.trim(if front { Side::Older } else { Side::Newer });
    }

    /// A page put the line at `position` back in the buffer, at its older
    /// end (`front`) or its newer end: a middle match there, and every one
    /// between it and the buffer, is the buffer's again.
    pub(crate) fn loaded(&mut self, position: &Position, front: bool) {
        if let Some(i) = self.middle_index(position) {
            if front {
                self.before = self.before.min(i);
            } else {
                self.after = self.after.min(self.middle.len() - 1 - i);
            }
        }
    }

    /// The buffer started again (a tail, Home's page, a jump's page),
    /// holding the lines at `held`: the middle's matches before the first
    /// held are on its older side, those after the last on its newer side.
    /// Holding none, the middle is all on the older side when the buffer
    /// is past it (`past`), else all on the newer.
    pub(crate) fn placed<'a>(&mut self, held: impl IntoIterator<Item = &'a Position>, past: bool) {
        let mut span: Option<(usize, usize)> = None;
        for i in held.into_iter().filter_map(|p| self.middle_index(p)) {
            span = Some(span.map_or((i, i), |(first, last)| (first.min(i), last.max(i))));
        }
        let len = self.middle.len();
        (self.before, self.after) = match span {
            Some((first, last)) => (first, len - 1 - last),
            None if past => (len, 0),
            None => (0, len),
        };
        self.trim(Side::Older);
        self.trim(Side::Newer);
    }

    /// The matches outside the buffer on its older side and on its newer
    /// side: the parts and the middle's ends.
    #[cfg(test)]
    pub(crate) fn sides(&self) -> (usize, usize) {
        (
            self.older.len() + self.before,
            self.newer.len() + self.after,
        )
    }

    /// Whether `position` is in the newer part.
    pub(crate) fn in_newer(&self, position: &Position) -> bool {
        matches!(self.known.get(position), Some(Part::Newer(_)))
    }

    /// Whether the follow's matches can join the newest end: the newer
    /// side wasn't read (its matches and the follow's can't be put in
    /// order) and the cap dropped none there (they would join after a
    /// gap).
    pub(crate) fn joins_follow(&self) -> bool {
        !self.read_newer() && !self.lost_newest
    }

    pub(crate) fn len(&self) -> usize {
        self.older.len() + self.middle.len() + self.newer.len()
    }

    pub(crate) fn total(&self) -> usize {
        self.total
    }

    /// The `i`th match in log order.
    pub(crate) fn get(&self, i: usize) -> Option<&Hit> {
        let (o, m) = (self.older.len(), self.middle.len());
        if i < o {
            self.older.get(i)
        } else if i < o + m {
            self.middle.get(i - o)
        } else {
            self.newer.get(i - o - m)
        }
    }

    /// Where `position` is in log order.
    pub(crate) fn index_of(&self, position: &Position) -> Option<usize> {
        match *self.known.get(position)? {
            Part::Older(serial) => usize::try_from(serial - self.older_base).ok(),
            Part::Middle(serial) => {
                let offset = usize::try_from(serial - self.middle_base).ok()?;
                Some(self.older.len() + offset)
            }
            Part::Newer(serial) => {
                let offset = usize::try_from(serial - self.newer_base).ok()?;
                Some(self.older.len() + self.middle.len() + offset)
            }
        }
    }

    /// The matches before the `i`th, counted as the header numbers them.
    pub(crate) fn count_before(&self, i: usize) -> usize {
        let target = i.min(self.len());
        if target == 0 {
            return 0;
        }
        if target == self.len() {
            return self.total;
        }
        if let Some((cached_i, cached_sum)) = self.count_cache.get() {
            if cached_i == target {
                return cached_sum;
            }
            if target == cached_i + 1 {
                let sum = cached_sum + self.get(cached_i).map_or(0, |hit| hit.count);
                self.count_cache.set(Some((target, sum)));
                return sum;
            }
            if cached_i == target + 1 {
                let sum = cached_sum - self.get(target).map_or(0, |hit| hit.count);
                self.count_cache.set(Some((target, sum)));
                return sum;
            }
        }
        let sum = self
            .older
            .iter()
            .chain(&self.middle)
            .chain(&self.newer)
            .take(target)
            .map(|hit| hit.count)
            .sum();
        self.count_cache.set(Some((target, sum)));
        sum
    }

    /// Where the buffer was when the search started, with no match of its
    /// own: between the older part and the newer one.
    pub(crate) fn start_gap(&self) -> usize {
        self.older.len() + self.middle.len()
    }

    /// Whether the `i`th match can be jumped to, `None` past either end:
    /// in a part whose side still sends farthest first, its order isn't
    /// final yet.
    pub(crate) fn known(&self, i: usize) -> bool {
        let (o, m) = (self.older.len(), self.middle.len());
        if i < o {
            self.older_side.nearest_known()
        } else if i < o + m {
            true
        } else {
            i < self.len() && self.newer_side.nearest_known()
        }
    }

    /// Whether the newer side was asked for (reading or ended).
    pub(crate) fn read_newer(&self) -> bool {
        self.newer_side.running || self.newer_side.end.is_some()
    }

    /// Whether a side still reads.
    pub(crate) fn running(&self) -> bool {
        self.older_side.running || self.newer_side.running
    }

    /// Whether a side stopped at its cap, holds its cap's matches (the
    /// middle's outside the buffer included), or the cap has dropped one.
    pub(crate) fn capped(&self) -> bool {
        [&self.older_side, &self.newer_side]
            .iter()
            .any(|s| s.end == Some(SearchEnd::Capped))
            || self.older.len() + self.before >= self.cap
            || self.newer.len() + self.after >= self.cap
            || self.lost_oldest
            || self.lost_newest
    }

    /// Whether a side ended failed.
    pub(crate) fn failed(&self) -> bool {
        [&self.older_side, &self.newer_side]
            .iter()
            .any(|s| matches!(s.end, Some(SearchEnd::Failed(_))))
    }

    /// How far back the search has read: the age of the last entry a side
    /// read, from the search's start (tui spec, "Progress").
    pub(crate) fn back(&self) -> Option<String> {
        let reached = self.reached?;
        Some(age(self.started.duration_since(reached)))
    }
}

/// An age as the progress shows it: whole minutes under an hour, hours
/// under two days, then days; at least `1 min`. Why not jiff's friendly
/// printer (<https://docs.rs/jiff/1.1.1/jiff/fmt/friendly/struct.SpanPrinter.html>):
/// each of its designators is one label set (`min`/`hr`, or `m`/`h`/`d`),
/// none mixes `min`, `h` and `days`, and the spec's hours up to two days
/// need a rule of their own; indicatif's `HumanDuration` shows one unit,
/// rounded.
pub(crate) fn age(age: jiff::SignedDuration) -> String {
    let secs = age.as_secs().max(0);
    if secs < 3_600 {
        format!("{} min", (secs / 60).max(1))
    } else if secs < 2 * 86_400 {
        format!("{} h", secs / 3_600)
    } else {
        format!("{} days", secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::position;

    fn hit(n: u64) -> Hit {
        Hit {
            position: position(n),
            count: 1,
        }
    }

    fn found(ns: &[u64]) -> Vec<Found> {
        ns.iter()
            .map(|&n| Found {
                position: position(n),
                time: None,
                count: 1,
            })
            .collect()
    }

    /// The matches' positions in log order.
    fn order(whole: &Whole) -> Vec<Position> {
        (0..whole.len())
            .map(|i| whole.get(i).expect("in range").position.clone())
            .collect()
    }

    fn positions(ns: &[u64]) -> Vec<Position> {
        ns.iter().map(|&n| position(n)).collect()
    }

    fn start(middle: &[u64], cap: usize) -> Whole {
        Whole::new(
            1,
            Timestamp::UNIX_EPOCH,
            middle.iter().map(|&n| hit(n)).collect(),
            true,
            true,
            cap,
        )
    }

    /// Each side's matches join in log order, whichever order they come in.
    #[test]
    fn the_parts_join_in_log_order() {
        for (older_order, newer_order) in [
            (Order::NearestFirst, Order::FarthestFirst),
            (Order::FarthestFirst, Order::NearestFirst),
        ] {
            let mut whole = start(&[50, 51], 10);
            let older: &[&[u64]] = match older_order {
                Order::NearestFirst => &[&[40, 30], &[20]],
                Order::FarthestFirst => &[&[20], &[30, 40]],
            };
            let newer: &[&[u64]] = match newer_order {
                Order::NearestFirst => &[&[60, 70], &[80]],
                Order::FarthestFirst => &[&[80], &[70, 60]],
            };
            for step in older {
                whole.step(Side::Older, older_order, found(step), None, None);
            }
            for step in newer {
                whole.step(Side::Newer, newer_order, found(step), None, None);
            }
            assert_eq!(order(&whole), positions(&[20, 30, 40, 50, 51, 60, 70, 80]));
            assert_eq!(whole.total(), 8);
            assert_eq!(whole.index_of(&position(60)), Some(5));
            assert_eq!(whole.count_before(5), 5);
        }
    }

    /// The cap keeps a side's nearest matches; a match is held once.
    #[test]
    fn the_cap_keeps_the_nearest() {
        let mut whole = start(&[], 3);
        whole.step(
            Side::Older,
            Order::FarthestFirst,
            found(&[1, 2, 3, 4, 5]),
            None,
            None,
        );
        assert_eq!(order(&whole), positions(&[3, 4, 5]));
        whole.step(
            Side::Newer,
            Order::FarthestFirst,
            found(&[90, 80, 70, 60]),
            None,
            None,
        );
        assert_eq!(order(&whole), positions(&[3, 4, 5, 60, 70, 80]));
        assert_eq!(whole.total(), 6);
        assert!(whole.capped());
        whole.step(Side::Older, Order::FarthestFirst, found(&[5]), None, None);
        assert_eq!(whole.total(), 6);
        assert_eq!(whole.index_of(&position(1)), None);
    }

    /// A side that sends farthest first isn't known until it ends; one
    /// that sends nearest first is known as it comes.
    #[test]
    fn a_farthest_first_side_is_known_at_its_end() {
        let mut whole = start(&[50], 10);
        whole.step(
            Side::Older,
            Order::FarthestFirst,
            found(&[10, 20]),
            None,
            None,
        );
        whole.step(Side::Newer, Order::NearestFirst, found(&[60]), None, None);
        assert!(!whole.known(1));
        assert!(whole.known(2));
        assert!(whole.known(3));
        assert!(!whole.known(4));
        whole.step(
            Side::Older,
            Order::FarthestFirst,
            Vec::new(),
            None,
            Some(SearchEnd::Done),
        );
        assert!(whole.known(1));
        assert!(whole.running());
        whole.step(
            Side::Newer,
            Order::NearestFirst,
            Vec::new(),
            None,
            Some(SearchEnd::Done),
        );
        assert!(!whole.running());
    }

    /// The follow's matches go at the newest end, once.
    #[test]
    fn followed_matches_go_at_the_end() {
        let mut whole = start(&[50], 10);
        whole.followed(hit(60));
        whole.followed(hit(60));
        assert_eq!(order(&whole), positions(&[50, 60]));
        whole.step(Side::Newer, Order::NearestFirst, found(&[70]), None, None);
        whole.followed(hit(80));
        assert_eq!(order(&whole), positions(&[50, 60, 70, 80]));
    }

    /// Where the buffer was at the start, between the parts; a part is
    /// known by its side's order, the middle always; a side that ended at
    /// its cap is capped however few it kept.
    #[test]
    fn the_parts_edges_and_the_cap() {
        let mut whole = start(&[50], 10);
        whole.step(
            Side::Older,
            Order::NearestFirst,
            found(&[40, 30]),
            None,
            None,
        );
        assert_eq!(whole.start_gap(), 3);
        whole.step(
            Side::Newer,
            Order::FarthestFirst,
            found(&[70, 60]),
            None,
            None,
        );
        assert!(whole.known(2), "the middle");
        assert!(
            !whole.known(3),
            "the newer part, still sending farthest first"
        );
        assert!(!whole.capped());
        whole.step(
            Side::Older,
            Order::NearestFirst,
            Vec::new(),
            None,
            Some(SearchEnd::Capped),
        );
        assert!(whole.capped());
        // Either part at the cap is capped, the other below it.
        let mut whole = start(&[], 2);
        whole.step(
            Side::Newer,
            Order::FarthestFirst,
            found(&[90, 80, 70]),
            None,
            None,
        );
        assert!(whole.capped());
        let mut whole = start(&[], 2);
        whole.step(
            Side::Older,
            Order::FarthestFirst,
            found(&[1, 2, 3]),
            None,
            None,
        );
        assert!(whole.capped());
    }

    /// The middle's matches outside the buffer count toward their side's
    /// cap with both parts empty: a buffer that holds none of them, and is
    /// before the middle, has them all on its newer side; one past the
    /// middle, all on its older side; under the cap, it isn't reached.
    #[test]
    fn the_middles_matches_alone_reach_the_cap() {
        let mut whole = start(&[50, 51], 2);
        whole.placed([], false);
        assert_eq!(whole.sides(), (0, 2));
        assert!(whole.capped(), "two on the newer side");
        let mut whole = start(&[50, 51], 2);
        whole.placed([], true);
        assert_eq!(whole.sides(), (2, 0));
        assert!(whole.capped(), "two on the older side");
        let mut whole = start(&[50, 51], 3);
        whole.placed([], false);
        assert_eq!(whole.sides(), (0, 2));
        assert!(!whole.capped(), "two under a cap of three");
    }

    /// The progress is how far back the search has read: the oldest time
    /// either side reached, kept when a later step (the newer side's)
    /// reached a newer one.
    #[test]
    fn the_progress_is_the_oldest_time_reached() {
        let started: Timestamp = "2026-11-20T12:00:00Z".parse().expect("time");
        let mut whole = Whole::new(1, started, Vec::new(), true, true, 10);
        assert_eq!(whole.back(), None);
        let ago = |hours: i64| started - jiff::SignedDuration::from_hours(hours);
        whole.step(
            Side::Older,
            Order::NearestFirst,
            found(&[5]),
            Some(ago(3)),
            None,
        );
        assert_eq!(whole.back().as_deref(), Some("3 h"));
        whole.step(
            Side::Newer,
            Order::FarthestFirst,
            found(&[9]),
            Some(ago(1)),
            None,
        );
        assert_eq!(whole.back().as_deref(), Some("3 h"));
        whole.step(
            Side::Older,
            Order::NearestFirst,
            found(&[2]),
            Some(ago(5)),
            None,
        );
        assert_eq!(whole.back().as_deref(), Some("5 h"));
        // A step that read nothing new leaves it.
        whole.step(Side::Newer, Order::FarthestFirst, Vec::new(), None, None);
        assert_eq!(whole.back().as_deref(), Some("5 h"));
    }

    /// The buffer's dropped lines put their middle matches on that side,
    /// under its cap: the farthest goes, the older part's first, then the
    /// middle's, in log order while the older side still sends farthest
    /// first; a page that loads one back gives it to the buffer again.
    #[test]
    fn dropped_middle_matches_count_toward_their_side() {
        let mut whole = start(&[50, 51, 52, 53], 3);
        whole.followed(hit(54));
        whole.dropped(&position(50), true);
        whole.step(
            Side::Older,
            Order::FarthestFirst,
            found(&[10, 20]),
            None,
            None,
        );
        assert!(whole.capped(), "two older and one dropped");
        whole.dropped(&position(51), true);
        assert_eq!(order(&whole), positions(&[20, 50, 51, 52, 53, 54]));
        whole.step(Side::Older, Order::FarthestFirst, found(&[30]), None, None);
        assert_eq!(order(&whole), positions(&[30, 50, 51, 52, 53, 54]));
        // A line that isn't the middle's changes nothing; one dropped
        // beyond the middle's first outside drops those before it too.
        whole.dropped(&position(30), true);
        whole.dropped(&position(53), true);
        assert_eq!(order(&whole), positions(&[51, 52, 53, 54]));
        assert_eq!(whole.total(), 4);
        assert_eq!(whole.index_of(&position(50)), None);
        // An older page loads 53 back: 54 alone is no side's. The cap
        // has dropped matches, so the indicator stays.
        assert_eq!(whole.sides(), (3, 0));
        whole.loaded(&position(53), true);
        assert_eq!(whole.sides(), (2, 0));
        assert!(whole.capped());
        whole.dropped(&position(54), false);
        assert_eq!(order(&whole), positions(&[51, 52, 53, 54]));
        assert_eq!(whole.sides(), (2, 1));
        whole.loaded(&position(54), false);
        assert_eq!(whole.sides(), (2, 0));
    }

    /// A line dropped at one end that the other side counted (the buffer
    /// moved since) leaves the sides counting each middle match once.
    #[test]
    fn a_drop_at_one_end_takes_it_from_the_other_side() {
        let mut whole = start(&[1, 2, 3, 4, 5, 6], 10);
        whole.dropped(&position(2), false);
        assert_eq!(whole.sides(), (0, 5));
        whole.dropped(&position(4), true);
        assert_eq!(whole.sides(), (4, 2));
        let mut whole = start(&[1, 2, 3, 4, 5, 6], 10);
        whole.dropped(&position(4), true);
        assert_eq!(whole.sides(), (4, 0));
        whole.dropped(&position(3), false);
        assert_eq!(whole.sides(), (2, 4));
    }

    /// The newer side's cap drops the newest: the follow's matches can't
    /// join after that gap.
    #[test]
    fn a_dropped_newest_match_stops_the_follow_joining() {
        let mut whole = Whole::new(
            1,
            Timestamp::UNIX_EPOCH,
            [1, 2, 3].iter().map(|&n| hit(n)).collect(),
            false,
            false,
            1,
        );
        whole.dropped(&position(3), false);
        assert!(whole.joins_follow());
        assert_eq!(whole.sides(), (0, 1));
        whole.dropped(&position(2), false);
        assert_eq!(order(&whole), positions(&[1, 2]));
        assert!(!whole.joins_follow());
    }

    /// A buffer started again holds some of the middle's matches, or none:
    /// the rest are on the side the buffer isn't.
    #[test]
    fn a_placed_buffer_splits_the_middle() {
        let mut whole = start(&[1, 2, 3, 4, 5], 2);
        whole.placed([&position(4), &position(3)], false);
        // Two on the older side, one on the newer: none over the cap.
        assert_eq!(whole.sides(), (2, 1));
        whole.dropped(&position(9), true);
        whole.dropped(&position(9), false);
        assert_eq!(order(&whole), positions(&[1, 2, 3, 4, 5]));
        whole.placed([&position(3), &position(2)], false);
        assert_eq!(whole.sides(), (1, 2));
        whole.dropped(&position(3), true);
        assert_eq!(order(&whole), positions(&[2, 3, 4, 5]));
        whole.placed([], true);
        whole.dropped(&position(9), true);
        assert_eq!(order(&whole), positions(&[4, 5]));
        whole.placed([], false);
        whole.dropped(&position(9), false);
        assert_eq!(order(&whole), positions(&[4, 5]));
        // With both newer, a newer side's match is a third: it goes.
        whole.step(Side::Newer, Order::NearestFirst, found(&[6]), None, None);
        assert_eq!(order(&whole), positions(&[4, 5]));
        whole.placed([&position(4), &position(5)], false);
        whole.step(Side::Newer, Order::NearestFirst, found(&[7]), None, None);
        assert_eq!(order(&whole), positions(&[4, 5, 7]));
        assert!(whole.in_newer(&position(7)));
        assert!(!whole.in_newer(&position(5)));
    }

    #[test]
    fn ages_read_as_minutes_hours_and_days() {
        assert_eq!(age(jiff::SignedDuration::from_secs(3_600)), "1 h");
        let secs = jiff::SignedDuration::from_secs;
        assert_eq!(age(secs(5)), "1 min");
        assert_eq!(age(secs(40 * 60)), "40 min");
        assert_eq!(age(secs(5 * 3_600)), "5 h");
        assert_eq!(age(secs(47 * 3_600)), "47 h");
        assert_eq!(age(secs(2 * 86_400)), "2 days");
        assert_eq!(age(secs(-5)), "1 min");
    }

    #[test]
    fn index_of_and_count_before_stay_exact_across_parts_and_trims() {
        let weighted = |ns: &[(u64, usize)]| -> Vec<Found> {
            ns.iter()
                .map(|&(n, count)| Found {
                    position: position(n),
                    time: None,
                    count,
                })
                .collect()
        };
        let mut whole = Whole::new(
            1,
            Timestamp::UNIX_EPOCH,
            vec![
                Hit {
                    position: position(10),
                    count: 2,
                },
                Hit {
                    position: position(11),
                    count: 3,
                },
            ],
            true,
            true,
            3,
        );
        // Older NearestFirst pushes front (negative serials), then trims front.
        whole.step(
            Side::Older,
            Order::NearestFirst,
            weighted(&[(4, 1), (3, 2), (2, 4), (1, 5)]),
            None,
            None,
        );
        // Newer FarthestFirst pushes front, then followed pushes back.
        whole.step(
            Side::Newer,
            Order::FarthestFirst,
            weighted(&[(22, 6), (21, 1)]),
            None,
            None,
        );
        whole.followed(Hit {
            position: position(23),
            count: 2,
        });
        assert_eq!(order(&whole), positions(&[2, 3, 4, 10, 11, 21, 22, 23]));
        assert_eq!(whole.index_of(&position(1)), None);
        let expected_counts = [0, 4, 6, 7, 9, 12, 13, 19, 21];
        for (i, pos) in [2, 3, 4, 10, 11, 21, 22, 23].into_iter().enumerate() {
            assert_eq!(whole.index_of(&position(pos)), Some(i), "pos {pos}");
        }
        // Exercise cache miss, hit, +1 step, -1 step, and boundary indices.
        assert_eq!(whole.count_before(0), expected_counts[0]);
        assert_eq!(whole.count_before(3), expected_counts[3]);
        assert_eq!(whole.count_before(3), expected_counts[3]);
        assert_eq!(whole.count_before(4), expected_counts[4]);
        assert_eq!(whole.count_before(5), expected_counts[5]);
        assert_eq!(whole.count_before(4), expected_counts[4]);
        assert_eq!(whole.count_before(3), expected_counts[3]);
        assert_eq!(whole.count_before(8), expected_counts[8]);
        assert_eq!(whole.count_before(99), expected_counts[8]);
        // `hold`-only mutation (under cap) invalidates the cached count_before.
        let mut under_cap = Whole::new(
            2,
            Timestamp::UNIX_EPOCH,
            vec![
                Hit {
                    position: position(10),
                    count: 2,
                },
                Hit {
                    position: position(11),
                    count: 3,
                },
            ],
            true,
            true,
            10,
        );
        assert_eq!(under_cap.count_before(1), 2);
        under_cap.step(
            Side::Older,
            Order::NearestFirst,
            weighted(&[(9, 7)]),
            None,
            None,
        );
        assert_eq!(under_cap.count_before(1), 7);
        // `forget`-only mutation (`dropped` triggering `trim`) invalidates the cache.
        assert_eq!(whole.count_before(4), expected_counts[4]);
        whole.dropped(&position(10), true);
        // Cap is 3 on older: pos 2 (count 4) was trimmed from older front.
        assert_eq!(whole.index_of(&position(2)), None);
        assert_eq!(whole.index_of(&position(3)), Some(0));
        assert_eq!(whole.count_before(4), 2 + 1 + 2 + 3);
    }
}
