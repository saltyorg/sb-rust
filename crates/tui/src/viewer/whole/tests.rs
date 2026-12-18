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
